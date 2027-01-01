// Run with node --experimental-strip-types --test tests/nodeEdits.mjs
import test from "node:test";
import assert from "node:assert/strict";
import { addNode, editNode } from "../lib/nodeEdits.ts";

test("insert before layout metadata and skip used IDs", () => {
  const layout = "%% OXDRAW LAYOUT START\n%% {}\n%% OXDRAW LAYOUT END";
  const base = "graph TD\n    A --> C\n";
  const nodes = [{ id: "C" }, { id: "A" }];
  const next = addNode(base + layout, nodes, "C");
  assert.equal(next.id, "B");
  assert.equal(next.source.trimEnd(), base + "    C --> B[New step]\n" + layout);
  assert.equal(addNode(base, nodes).source, base + "    B[New step]\n");
});

test("change only the declaration, preserving labels, references and comments", () => {
  const before = 'graph TD\n%% B[Example]\nA["B[example]"] -->|B| B\nB';
  const after = "-->BB[Other]";
  const node = { id: "B" };
  let source = before + "[Retry?]" + after;
  for (const [shape, expected] of [["diamond", "{Retry?}"], ["stadium", "([Retry?])"], ["rectangle", "[Retry?]"]]) {
    source = editNode(source, node, shape, "Retry?");
    assert.equal(source, before + expected + after);
  }
});

test("give an implicit node a shape at its first reference", () => {
  assert.equal(editNode("graph TD\nA-->B-->C", { id: "B" }, "diamond", "OK?"),
    "graph TD\nA-->B{OK?}-->C");
});
