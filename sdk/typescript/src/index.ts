// Calls the API of a Bento server with an API key (ADR-0009). The functions are written from openapi.json by
// `pnpm run generate` (ADR-0006); `openDocument` writes descriptions with others, in Yjs.
import { type Client, createClient, createConfig } from "./client/client/index.ts";

export * from "./client/sdk.gen.ts";
export type * from "./client/types.gen.ts";
export { type BentoDocument, type DocumentOptions, openDocument } from "./documents.ts";
export { type Outcome, type RunContext, type RunnerOptions, runAgent, runOnce } from "./runner.ts";

/** A client for one server and one key: pass it as `client` to each function. Errors are thrown, with the `Problem`
 * of the server as their `response.data`. */
export function createBento(options: { baseUrl: string; token: string }): Client {
  return createClient(createConfig({ baseURL: options.baseUrl.replace(/\/+$/, ""), auth: options.token, throwOnError: true }));
}
