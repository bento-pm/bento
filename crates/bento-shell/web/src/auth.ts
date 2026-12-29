// The page is a public OAuth client of Bento (ADR-0013), with the scope `sessions` (ADR-0041).
export const REFRESH = "bento-shell:refresh";
const page = `${location.origin}/shell/`;
const client_id = `${page}.well-known/bento-extension.json`;
const resource = `${location.origin}/mcp`;

/** Bento wants the person to sign in again. */
export class SignedOut extends Error {}
/** They signed in, without letting the page run their sessions. */
export class Lacking extends Error {}

const base64url = (bytes: Uint8Array) =>
  btoa(String.fromCharCode(...bytes)).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
const random = () => base64url(crypto.getRandomValues(new Uint8Array(32)));

interface Tokens {
  access_token: string;
  refresh_token: string;
  expires_in: number;
  scope: string;
}

async function trade(form: Record<string, string>): Promise<Tokens> {
  const answer = await fetch("/oauth/token", {
    method: "POST",
    credentials: "omit",
    body: new URLSearchParams({ client_id, resource, ...form }),
  });
  // The person's to solve; anything else may pass by itself.
  if (answer.status === 400) throw new SignedOut();
  if (!answer.ok) throw new Error(`Bento: HTTP ${answer.status}`);
  return (await answer.json()) as Tokens;
}

export class Auth {
  #access = "";
  #until = 0;

  #keep(tokens: Tokens): void {
    // First: this refresh token is the only one that works now.
    localStorage.setItem(REFRESH, tokens.refresh_token);
    if (!tokens.scope.split(" ").includes("sessions")) {
      localStorage.removeItem(REFRESH);
      throw new Lacking();
    }
    this.#access = tokens.access_token;
    this.#until = Date.now() + tokens.expires_in * 1000;
  }

  /** Someone else signed in. */
  forget(): void {
    this.#access = "";
  }

  /** Leaves for Bento's consent page, which comes back to this page with `kept` in hand. */
  async signIn(kept: Record<string, string>): Promise<never> {
    const [state, verifier] = [random(), random()];
    sessionStorage.setItem(state, JSON.stringify({ ...kept, verifier }));
    const challenge = base64url(new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(verifier))));
    const asked = { response_type: "code", client_id, redirect_uri: page, state, scope: "sessions", resource };
    const pkce = { code_challenge: challenge, code_challenge_method: "S256" };
    location.assign(`/oauth/authorize?${new URLSearchParams({ ...asked, ...pkce })}`);
    return new Promise(() => {});
  }

  /** What was kept, when `query` is that of someone coming back from there. */
  kept(query: URLSearchParams): Record<string, string> | undefined {
    const state = query.get("state");
    const found = state && sessionStorage.getItem(state);
    if (!state || !found) return undefined;
    sessionStorage.removeItem(state);
    return JSON.parse(found) as Record<string, string>;
  }

  /** `kept`: as above. */
  async signedIn(query: URLSearchParams, kept: Record<string, string>): Promise<void> {
    const [code, code_verifier] = [query.get("code"), kept.verifier];
    if (!code || !code_verifier) throw new SignedOut();
    this.#keep(await trade({ grant_type: "authorization_code", code, redirect_uri: page, code_verifier }));
  }

  /** An access token with ten minutes left at least, other than `refused`. */
  async token(refused?: string): Promise<string> {
    const fresh = () => this.#access && this.#access !== refused && Date.now() < this.#until - 600_000;
    if (fresh()) return this.#access;
    // One tab at a time: a refresh token used twice revokes the grant.
    return navigator.locks.request(REFRESH, async () => {
      if (fresh()) return this.#access;
      const refresh_token = localStorage.getItem(REFRESH);
      if (!refresh_token) throw new SignedOut();
      try {
        this.#keep(await trade({ grant_type: "refresh_token", refresh_token }));
      } catch (e) {
        if (e instanceof SignedOut) localStorage.removeItem(REFRESH);
        throw e;
      }
      return this.#access;
    });
  }
}
