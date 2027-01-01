import type { NodeData } from "./types";

export type Palette = "light" | "dark" | "pastel";

// Each pair contains the surface and outline for one accent.
const accents = {
  blue:   { dark: ["#232c39", "#88bcff"], light: ["#e9f2ff", "#3673be"] },
  amber:  { dark: ["#362e23", "#ffcd80"], light: ["#fff4df", "#b47514"] },
  violet: { dark: ["#2d2839", "#c0a7ff"], light: ["#f2ecff", "#7954bf"] },
  coral:  { dark: ["#352527", "#ff969d"], light: ["#ffebee", "#c44f5a"] },
  green:  { dark: ["#20332e", "#83dab0"], light: ["#e2f7ef", "#24805f"] },
};

function accentFor(node: NodeData) {
  if (node.shape === "diamond") return accents.amber;
  if (/\b(error|failed|failure|reject)\b/i.test(node.label)) return accents.coral;
  if (node.shape === "stadium" || /\b(done|success|complete)\b/i.test(node.label)) return accents.green;
  if (node.shape === "cylinder" || /\b(queue|job|worker)\b/i.test(node.label)) return accents.violet;
  return accents.blue;
}

export function nodeColors(node: NodeData, palette: Palette) {
  if (palette === "pastel" || node.image) return;
  const [fill, stroke] = accentFor(node)[palette];
  const surface = node.fillColor || fill;
  const rgb = parseInt(surface.slice(1), 16);
  const brightness = (rgb >> 16) * 299 + ((rgb >> 8) & 255) * 587 + (rgb & 255) * 114;
  return {
    fill: surface,
    stroke: node.strokeColor || stroke,
    text: node.textColor || (brightness > 140000 ? "#1a202c" : "#f0f1f3"),
  };
}

// Apply the same presentation to the interactive SVG and its PNG export.
// Keep theme defaults out of the saved Mermaid source.
export function paintNodes(markup: string, nodes: NodeData[], palette: Palette) {
  if (!markup || palette === "pastel") return markup;
  const doc = new DOMParser().parseFromString(markup, "image/svg+xml");
  if (doc.querySelector("parsererror")) return markup;
  const byId = new Map(nodes.map(node => [node.id, node]));
  doc.querySelectorAll("g.node").forEach(group => {
    const node = byId.get(group.getAttribute("data-id") ?? "");
    const colors = node && nodeColors(node, palette);
    if (!colors) return;
    group.querySelectorAll("[stroke]").forEach(shape => {
      shape.setAttribute("stroke", colors.stroke);
      shape.setAttribute("stroke-width", "1.5");
      if (shape.hasAttribute("fill") && shape.getAttribute("fill") !== "none") {
        shape.setAttribute("fill", colors.fill);
      }
    });
    group.querySelectorAll("text").forEach(text => {
      text.setAttribute("fill", colors.text);
      text.setAttribute("font-family", "Arial, sans-serif");
      text.setAttribute("font-size", "15");
    });
  });
  return new XMLSerializer().serializeToString(doc.documentElement);
}
