import { defineConfig } from "@hey-api/openapi-ts";

// The API of the server, as `task openapi` writes it (ADR-0006). The live WebSocket is in `documents.ts`.
export default defineConfig({
  input: "../../openapi.json",
  // .ts: Node runs the tests from the sources, and tsc writes .js in dist.
  output: { path: "src/client", importFileExtension: ".ts" },
  // `orphans`: keep LiveMessage and LiveRequest, which only the WebSocket uses.
  parser: { filters: { operations: { exclude: ["GET /api/v1/workspaces/{id}/live"] }, orphans: true } },
  plugins: ["@hey-api/typescript", "@hey-api/sdk", "@hey-api/client-axios"],
});
