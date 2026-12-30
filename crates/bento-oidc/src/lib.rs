//! OpenID Connect: the authorization code flow with PKCE, behind one port. The library checks the signature, issuer,
//! audience, expiry and nonce of what a provider answers.

use std::error::Error;
use std::pin::Pin;
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine;
use base64::prelude::BASE64_URL_SAFE_NO_PAD as URL_SAFE_NO_PAD;
use bento_domain::ports::{OpenIdClient, Result, StoreError};
use bento_domain::{ExternalIdentity, IdentityProviderDetails, SignInAttempt};
use openidconnect::core::{
    CoreAuthenticationFlow, CoreClient, CoreClientAuthMethod, CoreProviderMetadata, CoreUserInfoClaims,
};
use openidconnect::{
    AsyncHttpClient, AuthType, AuthorizationCode, ClientId, ClientSecret, CsrfToken, EndpointMaybeSet, EndpointNotSet,
    EndpointSet, HttpRequest, HttpResponse, IssuerUrl, Nonce, OAuth2TokenResponse, PkceCodeChallenge, PkceCodeVerifier,
    RedirectUrl, Scope, TokenResponse,
};
use reqwest::redirect::Policy;
use serde_json::Value;

type Client =
    CoreClient<EndpointSet, EndpointNotSet, EndpointNotSet, EndpointNotSet, EndpointMaybeSet, EndpointMaybeSet>;

pub struct OpenId(reqwest::Client);

impl OpenId {
    pub fn new() -> Result<Self> {
        // A redirect could lead these requests, and the client secret, to another server.
        let http = reqwest::Client::builder().redirect(Policy::none()).timeout(Duration::from_secs(10));
        http.build().map(Self).map_err(StoreError::backend)
    }

    /// Reads the addresses and the keys of the provider.
    // shortcut: two requests at each step of a sign-in, cache them when a provider limits its callers.
    async fn discover(&self, issuer: &str) -> Result<CoreProviderMetadata> {
        let issuer = IssuerUrl::new(issuer.to_owned()).map_err(StoreError::backend)?;
        CoreProviderMetadata::discover_async(issuer, self).await.map_err(StoreError::backend)
    }

    async fn client(&self, provider: &IdentityProviderDetails, redirect_uri: &str) -> Result<Client> {
        let found = self.discover(&provider.issuer).await?;
        let methods = found.token_endpoint_auth_methods_supported().cloned().unwrap_or_default();
        let in_body = methods.contains(&CoreClientAuthMethod::ClientSecretPost)
            && !methods.contains(&CoreClientAuthMethod::ClientSecretBasic);
        let secret = ClientSecret::new(provider.client_secret.clone());
        let client = CoreClient::from_provider_metadata(found, ClientId::new(provider.client_id.clone()), Some(secret))
            .set_redirect_uri(RedirectUrl::new(redirect_uri.to_owned()).map_err(StoreError::backend)?);
        Ok(if in_body { client.set_auth_type(AuthType::RequestBody) } else { client })
    }
}

impl<'c> AsyncHttpClient<'c> for OpenId {
    type Error = reqwest::Error;
    type Future = Pin<Box<dyn Future<Output = std::result::Result<HttpResponse, reqwest::Error>> + Send + 'c>>;

    fn call(&'c self, request: HttpRequest) -> Self::Future {
        Box::pin(async move {
            let answer = self.0.execute(request.try_into()?).await?;
            let (status, headers) = (answer.status(), answer.headers().clone());
            let mut response = HttpResponse::new(answer.bytes().await?.to_vec());
            *response.status_mut() = status;
            *response.headers_mut() = headers;
            Ok(response)
        })
    }
}

/// The groups an ID token lists in a claim: its name, or the way to it with dots. None when it is missing, as providers
/// leave an empty list out.
fn listed(token: &str, claim: &str) -> Vec<String> {
    let body = token.split('.').nth(1).and_then(|body| URL_SAFE_NO_PAD.decode(body).ok());
    let claims: Value = body.and_then(|body| serde_json::from_slice(&body).ok()).unwrap_or_default();
    let found = claims.get(claim).or_else(|| claim.split('.').try_fold(&claims, |at, part| at.get(part)));
    match found {
        Some(Value::Array(groups)) => groups.iter().filter_map(Value::as_str).map(str::to_owned).collect(),
        Some(Value::String(group)) => vec![group.clone()],
        _ => Vec::new(),
    }
}

/// What went wrong, with its causes, on one line.
fn explain(e: &StoreError) -> String {
    let mut words = Vec::new();
    let mut cause = e.source();
    while let Some(e) = cause {
        words.push(e.to_string());
        cause = e.source();
    }
    words.dedup();
    words.join(": ")
}

#[async_trait]
impl OpenIdClient for OpenId {
    async fn check(&self, issuer: &str) -> Result<()> {
        self.discover(issuer).await.map(drop).map_err(|e| StoreError::Invalid(explain(&e)))
    }

    async fn begin(&self, provider: &IdentityProviderDetails, redirect_uri: &str) -> Result<SignInAttempt> {
        let client = self.client(provider, redirect_uri).await?;
        let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();
        let (url, state, nonce) = client
            .authorize_url(CoreAuthenticationFlow::AuthorizationCode, CsrfToken::new_random, Nonce::new_random)
            .add_scope(Scope::new("email".into()))
            .add_scope(Scope::new("profile".into()))
            .set_pkce_challenge(challenge)
            .url();
        Ok(SignInAttempt {
            url: url.into(),
            state: state.into_secret(),
            nonce: nonce.secret().clone(),
            verifier: verifier.into_secret(),
        })
    }

    async fn finish(
        &self,
        provider: &IdentityProviderDetails,
        redirect_uri: &str,
        code: &str,
        attempt: &SignInAttempt,
        groups: Option<&str>,
    ) -> Result<ExternalIdentity> {
        let client = self.client(provider, redirect_uri).await?;
        let tokens = client
            .exchange_code(AuthorizationCode::new(code.to_owned()))
            .map_err(StoreError::backend)?
            .set_pkce_verifier(PkceCodeVerifier::new(attempt.verifier.clone()))
            .request_async(self)
            .await
            .map_err(StoreError::backend)?;
        let id_token = tokens.id_token().ok_or_else(|| StoreError::backend("the provider sent no ID token"))?;
        let claims = id_token
            .claims(&client.id_token_verifier(), &Nonce::new(attempt.nonce.clone()))
            .map_err(StoreError::backend)?;
        let subject = claims.subject();
        let mut email = claims.email().map(|email| email.as_str().to_owned());
        let mut verified = claims.email_verified();
        let mut name = claims.name().and_then(|name| name.get(None)).map(|name| name.as_str().to_owned());
        // Some providers keep the ID token small, and say the rest apart.
        if email.is_none() && client.user_info_url().is_some() {
            let more: CoreUserInfoClaims = client
                .user_info(tokens.access_token().clone(), Some(subject.clone()))
                .map_err(StoreError::backend)?
                .request_async(self)
                .await
                .map_err(StoreError::backend)?;
            email = more.email().map(|email| email.as_str().to_owned());
            verified = more.email_verified();
            name = name.or_else(|| more.name().and_then(|name| name.get(None)).map(|name| name.as_str().to_owned()));
        }
        Ok(ExternalIdentity {
            subject: subject.as_str().to_owned(),
            email: email.filter(|_| verified == Some(true)),
            name: name.unwrap_or_default(),
            // Its signature is checked above.
            groups: groups.map(|claim| listed(&id_token.to_string(), claim)).unwrap_or_default(),
        })
    }
}

#[cfg(test)]
mod tests;
