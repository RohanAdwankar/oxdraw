import type { NodeData } from "./types";

export function addNode(source: string, nodes: NodeData[], parent?: string) {
  const used = new Set(nodes.map(node => node.id));
  let i = 0;
  let id;
  do {
    id = i < 26 ? String.fromCharCode(65 + i) : "N" + i;
    i++;
  } while (used.has(id));

  const line = "    " + (parent ? parent + " --> " : "") + id + "[New step]";
  const layout = source.search(/^\s*%% OXDRAW LAYOUT START/m);
  const definition = layout < 0 ? source : source.slice(0, layout);
  const tail = layout < 0 ? "" : source.slice(layout);
  return { id, source: definition.trimEnd() + "\n" + line + "\n" + tail };
}

const wrappers = {
  rectangle: ["[", "]"],
  diamond: ["{", "}"],
  stadium: ["([", "])"],
};

export function editNode(source: string, node: NodeData, shape: string, label: string) {
  const [open, close] = wrappers[shape as keyof typeof wrappers];
  const value = label.trim() || node.id;
  if (/["\n\r]/.test(value)) throw new Error("Use a single line without double quotes.");
  const text = /[()[\]{};|]|--/.test(value) ? '"' + value + '"' : value;
  const spec = node.id + open + text + close;

  // Skip comments, edge labels and other nodes' labels, including quoted text.
  const tokens = /%%[^\n]*|\|[^|\n]*\||[\w.-]+?(?=-->|---)|[\w.-]+(?:[ \t]*(?:\(\[(?:"[^"\n]*"|[^\]\n]*)\]\)|\[(?:"[^"\n]*"|[^\]\n]*)\]|\{(?:"[^"\n]*"|[^}\n]*)\}|\((?:"[^"\n]*"|[^)\n]*)\)))?/g;
  let implicit;
  for (const match of source.matchAll(tokens)) {
    const token = match[0];
    if (token === node.id) {
      implicit ??= match.index;
    } else if (token.split(/[\s[({]/, 1)[0] === node.id) {
      return source.slice(0, match.index) + spec + source.slice(match.index + token.length);
    }
  }
  if (implicit === undefined) throw new Error("Edit this node directly in the source.");
  return source.slice(0, implicit) + spec + source.slice(implicit + node.id.length);
}
