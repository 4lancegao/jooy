import assert from "node:assert/strict";
import { JOOY_OPENRPC_METHODS, JooyHttpClient, JooyHttpError } from "../dist/index.js";

assert.ok(Array.isArray(JOOY_OPENRPC_METHODS));
assert.ok(JOOY_OPENRPC_METHODS.includes("packs.list"));
assert.ok(JOOY_OPENRPC_METHODS.includes("webhook.trigger"));
assert.ok(JOOY_OPENRPC_METHODS.includes("preview.act"));
assert.ok(JOOY_OPENRPC_METHODS.includes("token.create"));

// Unit check: 403 Forbidden workspace isolation surfaces typed `JooyHttpError`
const mockClient = new JooyHttpClient({
  baseUrl: "http://127.0.0.1:7777",
  token: "jooy_scoped_unit_test",
  fetchImpl: async () =>
    new Response(
      JSON.stringify({
        jsonrpc: "2.0",
        id: "sdk-1",
        error: {
          code: -32003,
          error_key: "WORKSPACE_SCOPE_FORBIDDEN",
          message: "Scoped token cannot access foreign workspace.",
          hint: null,
        },
      }),
      { status: 403, headers: { "Content-Type": "application/json" } },
    ),
});

await assert.rejects(
  () => mockClient.getApp("foreign-shop"),
  (err) =>
    err instanceof JooyHttpError &&
    err.statusCode === 403 &&
    err.errorKey === "WORKSPACE_SCOPE_FORBIDDEN",
);

console.log(`[@jooy/sdk] Verified ${JOOY_OPENRPC_METHODS.length} OpenRPC methods & typed 403 error handling.`);
