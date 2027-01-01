import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import ts from "typescript";

const code = ts.transpileModule(readFileSync(new URL("../lib/api.ts", import.meta.url), "utf8"), {
  compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
}).outputText;
const storage = new Map([["oxdraw.local.source.v1", "private"]]);
function load(hash, mode = "local") {
  const api = {};
  const window = {
    location: { hash },
    localStorage: { getItem: key => storage.get(key), setItem: (k,v) => storage.set(k,v) },
  };
  const wasm = {
    createWasmEditor: async source => ({
      viewModel: () => ({source}),
      setSource: value => { source = value; },
      source: () => source,
    }),
  };
  const fetch = async (path, options) => {
    assert.equal(path, "/api/diagram/layout");
    assert.deepEqual(JSON.parse(options.body), { edges: { ab: {points: []} } });
    return { ok: true };
  };
  new Function("exports", "require", "window", "process", "fetch", code)(
    api, () => wasm, window, { env: { NEXT_PUBLIC_OXDRAW_MODE: mode } }, fetch
  );
  return api;
}
const link = "#d=txt." + Buffer.from("shared").toString("base64url");
const editor = load(link);
assert.equal((await editor.fetchDiagram()).source, "shared");
await editor.updateSource("edited");
assert.equal((await load(link).fetchDiagram()).source, "edited");
assert.equal((await load("").fetchDiagram()).source, "private");
await load("", "server").updateLayout({edges: {ab: {points: null}}});
