use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::convert::TryInto;
use std::fmt::Write;
use tiny_skia::{Pixmap, Transform};

use crate::*;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LayoutOverrides {
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub nodes: HashMap<String, Point>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub edges: HashMap<String, EdgeOverride>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub node_styles: HashMap<String, NodeStyleOverride>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub edge_styles: HashMap<String, EdgeStyleOverride>,
    #[serde(default, skip_serializing_if = "GanttOverrides::is_empty")]
    pub gantt: GanttOverrides,
}

#[derive(Debug, Clone)]
pub struct Subgraph {
    pub id: String,
    pub label: String,
    pub nodes: Vec<String>,
    pub children: Vec<Subgraph>,
    pub order: usize,
}

#[derive(Debug, Clone)]
struct SubgraphBuilder {
    id: String,
    label: String,
    nodes: Vec<String>,
    children: Vec<SubgraphBuilder>,
    order: usize,
}

impl SubgraphBuilder {
    fn new(id: String, label: String, order: usize) -> Self {
        Self {
            id,
            label,
            nodes: Vec::new(),
            children: Vec::new(),
            order,
        }
    }

    fn into_subgraph(self) -> Subgraph {
        Subgraph {
            id: self.id,
            label: self.label,
            nodes: self.nodes,
            children: self
                .children
                .into_iter()
                .map(SubgraphBuilder::into_subgraph)
                .collect(),
            order: self.order,
        }
    }
}

#[derive(Debug, Clone)]
pub enum DiagramKind {
    Flowchart,
    Gantt(GanttData),
}

#[derive(Debug, Clone)]
pub struct GanttData {
    pub title: Option<String>,
    pub date_format: String,
    pub sections: Vec<String>,
    pub tasks: Vec<GanttTask>,
    pub original_source: String,
}

#[derive(Debug, Clone)]
pub struct GanttTask {
    pub id: String,
    pub label: String,
    pub section_index: usize,
    pub start_day: f64,
    pub end_day: f64,
    pub milestone: bool,
}

#[derive(Debug, Clone)]
pub struct Diagram {
    pub kind: DiagramKind,
    pub direction: Direction,
    pub nodes: HashMap<String, Node>,
    pub order: Vec<String>,
    pub edges: Vec<Edge>,
    pub subgraphs: Vec<Subgraph>,
    pub node_membership: HashMap<String, Vec<String>>,
}

impl LayoutOverrides {
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
            && self.edges.is_empty()
            && self.node_styles.is_empty()
            && self.edge_styles.is_empty()
            && self.gantt.is_empty()
    }

    pub fn prune(&mut self, nodes: &HashSet<String>, edges: &HashSet<String>) {
        self.nodes.retain(|id, _| nodes.contains(id));
        self.edges.retain(|id, _| edges.contains(id));
        self.node_styles.retain(|id, _| nodes.contains(id));
        self.edge_styles.retain(|id, _| edges.contains(id));
        self.gantt.tasks.retain(|id, _| nodes.contains(id));
        self.gantt.tasks.retain(|_, task| !task.is_empty());
    }
}

impl Diagram {
    pub fn parse(definition: &str) -> Result<Self> {
        let definition = extract_mermaid_diagram_source(definition);
        let mut image_comments: HashMap<String, NodeImage> = HashMap::new();
        let mut content_lines: Vec<String> = Vec::new();
        let mut in_frontmatter = false;
        let mut seen_content = false;

        for raw_line in definition.lines() {
            let trimmed = raw_line.trim();
            if trimmed.is_empty() {
                continue;
            }

            if trimmed == "---" && !seen_content {
                in_frontmatter = !in_frontmatter;
                continue;
            }

            if in_frontmatter {
                continue;
            }

            if trimmed.starts_with("%%") {
                if let Some((node_id, image)) = parse_image_comment(trimmed)? {
                    image_comments.insert(node_id, image);
                }
                continue;
            }

            content_lines.push(trimmed.to_string());
            seen_content = true;
        }

        let mut lines = content_lines.into_iter();

        let header = lines.next().ok_or_else(|| {
            anyhow!("diagram definition must start with a 'graph' or 'gantt' declaration")
        })?;

        let keyword = header
            .split_whitespace()
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();

        if keyword == "gantt" {
            return parse_gantt_diagram(lines.collect(), &definition);
        }

        let mut statements = split_statements(&header).into_iter();
        let direction = parse_graph_header(&statements.next().unwrap())?;
        let lines = statements.chain(lines);

        let mut nodes = HashMap::new();
        let mut order = Vec::new();
        let mut edges = Vec::new();
        let mut node_membership: HashMap<String, Vec<String>> = HashMap::new();
        let mut subgraph_stack: Vec<SubgraphBuilder> = Vec::new();
        let mut top_subgraphs: Vec<SubgraphBuilder> = Vec::new();
        let mut seen_subgraph_ids: HashSet<String> = HashSet::new();
        let mut subgraph_counter = 0_usize;

        for raw_line in lines.flat_map(|line| split_statements(&line)) {
            let line = raw_line.trim();
            if line.is_empty() {
                continue;
            }
            if let Some(rest) = line
                .strip_prefix("subgraph")
                .filter(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace))
            {
                let (id, label) = parse_subgraph_header(rest)?;
                if !seen_subgraph_ids.insert(id.clone()) {
                    bail!("duplicate subgraph identifier '{id}'");
                }
                let builder = SubgraphBuilder::new(id, label, subgraph_counter);
                subgraph_counter += 1;
                subgraph_stack.push(builder);
                continue;
            }

            if line.eq_ignore_ascii_case("end") {
                let builder = subgraph_stack
                    .pop()
                    .ok_or_else(|| anyhow!("encountered 'end' without matching 'subgraph'"))?;
                if let Some(parent) = subgraph_stack.last_mut() {
                    parent.children.push(builder);
                } else {
                    top_subgraphs.push(builder);
                }
                continue;
            }

            if let Some(rest) = line.strip_prefix("direction") {
                let token = rest.trim().to_ascii_uppercase();
                if matches!(token.as_str(), "TD" | "TB" | "BT" | "LR" | "RL") {
                    // Mermaid's per-subgraph `direction <TD|BT|LR|RL>` directive.
                    // oxdraw's layout engine only honors a single top-level
                    // direction, so there is nothing to apply yet, but the
                    // directive must still be consumed here instead of falling
                    // through to node parsing, which previously turned it into
                    // a literal "direction LR" node.
                    continue;
                }
            }

            if matches!(
                line.split_whitespace().next(),
                Some("classDef" | "class" | "style" | "linkStyle" | "click")
            ) {
                // Styling and interaction statements have no layout effect.
                continue;
            }

            let parsed = parse_edge_line(
                line,
                &mut nodes,
                &mut order,
                &mut node_membership,
                &mut subgraph_stack,
            )?;
            if !parsed.is_empty() {
                edges.extend(parsed);
                continue;
            }

            if parse_node_line(
                line,
                &mut nodes,
                &mut order,
                &mut node_membership,
                &mut subgraph_stack,
            )? {
                continue;
            }
        }

        if let Some(unclosed) = subgraph_stack.last() {
            bail!("subgraph '{}' missing closing 'end'", unclosed.id);
        }

        for (node_id, image) in image_comments {
            let Some(node) = nodes.get_mut(&node_id) else {
                bail!("image comment references unknown node '{node_id}'");
            };
            apply_image_to_node(node, image);
        }

        if nodes.is_empty() {
            bail!("diagram does not declare any nodes");
        }

        Ok(Self {
            kind: DiagramKind::Flowchart,
            direction,
            nodes,
            order,
            edges,
            subgraphs: top_subgraphs
                .into_iter()
                .map(SubgraphBuilder::into_subgraph)
                .collect(),
            node_membership,
        })
    }

    pub fn render_svg(
        &self,
        background: &str,
        overrides: Option<&LayoutOverrides>,
    ) -> Result<String> {
        self.render_svg_with_margin(background, overrides, LAYOUT_MARGIN)
    }

    /// Like `render_svg`, with `margin` pixels of empty space around the diagram.
    /// Gantt charts have a fixed layout and ignore it.
    pub fn render_svg_with_margin(
        &self,
        background: &str,
        overrides: Option<&LayoutOverrides>,
        margin: f32,
    ) -> Result<String> {
        if let DiagramKind::Gantt(gantt) = &self.kind {
            return self.render_gantt_svg(gantt, background, overrides);
        }

        let layout = self.layout(overrides)?;
        let geometry = align_geometry_with_margin(
            &layout.final_positions,
            &layout.final_routes,
            &self.edges,
            &self.subgraphs,
            &self.nodes,
            overrides,
            margin,
        )?;

        let mut clip_defs = String::new();
        for id in &self.order {
            let Some(node) = self.nodes.get(id) else {
                continue;
            };
            if node.image.is_none() {
                continue;
            }
            let position = geometry
                .positions
                .get(id)
                .copied()
                .ok_or_else(|| anyhow!("missing geometry for node '{id}'"))?;
            let clip_id = svg_safe_id("oxdraw-node-clip-", id);
            write!(clip_defs, "    <clipPath id=\"{}\">\n", clip_id)?;
            node.shape
                .render_svg_clip_shape(&mut clip_defs, position, node.width, node.height)?;
            clip_defs.push_str("    </clipPath>\n");
        }

        let mut svg = String::new();
        write!(
            svg,
            r##"<?xml version="1.0" encoding="UTF-8"?>
<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="{:.0}" height="{:.0}" viewBox="0 0 {:.0} {:.0}" font-family="Inter, system-ui, sans-serif">
  <defs>
        <marker id="arrow-end" markerWidth="8" markerHeight="8" refX="6" refY="4" orient="auto" markerUnits="strokeWidth">
            <path d="M1,1 L6,4 L1,7 z" fill="context-stroke" />
        </marker>
        <marker id="arrow-start" markerWidth="8" markerHeight="8" refX="2" refY="4" orient="auto" markerUnits="strokeWidth">
            <path d="M7,1 L2,4 L7,7 z" fill="context-stroke" />
        </marker>
"##,
            geometry.width, geometry.height, geometry.width, geometry.height,
        )?;
        svg.push_str(&clip_defs);
        write!(
            svg,
            "  </defs>\n  <rect width=\"100%\" height=\"100%\" fill=\"{}\" />\n",
            escape_xml(background)
        )?;

        let subgraph_fill = "#edf2f7";
        let subgraph_stroke = "#a0aec0";
        let subgraph_label = "#2d3748";

        for subgraph in &geometry.subgraphs {
            write!(
                svg,
                "  <g class=\"subgraph\" data-id=\"{}\">\n    <rect x=\"{:.1}\" y=\"{:.1}\" width=\"{:.1}\" height=\"{:.1}\" rx=\"16\" ry=\"16\" fill=\"{}\" fill-opacity=\"0.7\" stroke=\"{}\" stroke-width=\"1.5\" />\n    <text x=\"{:.1}\" y=\"{:.1}\" fill=\"{}\" font-size=\"14\" font-weight=\"600\" text-anchor=\"start\" dominant-baseline=\"hanging\">{}</text>\n  </g>\n",
                escape_xml(&subgraph.id),
                subgraph.x,
                subgraph.y,
                subgraph.width,
                subgraph.height,
                subgraph_fill,
                subgraph_stroke,
                subgraph.label_x,
                subgraph.label_y,
                subgraph_label,
                escape_xml(&subgraph.label)
            )?;
        }

        for edge in &self.edges {
            let id = edge_identifier(edge);
            let route = geometry
                .edges
                .get(&id)
                .cloned()
                .ok_or_else(|| anyhow!("missing geometry for edge '{id}'"))?;

            write!(
                svg,
                "  <g class=\"edge\" data-id=\"{}\">\n",
                escape_xml(&id)
            )?;

            let mut stroke_color = "#2d3748".to_string();
            let mut effective_kind = edge.kind;
            let mut arrow_direction = edge.arrow;

            if let Some(overrides) = overrides {
                if let Some(style) = overrides.edge_styles.get(&id) {
                    if let Some(line) = style.line {
                        effective_kind = line;
                    }
                    if let Some(color) = &style.color {
                        stroke_color = color.clone();
                    }
                    if let Some(direction) = style.arrow {
                        arrow_direction = direction;
                    }
                }
            }

            let stroke_width_value = edge_stroke_width(effective_kind);
            let (dash_pattern, stroke_opacity) = match effective_kind {
                EdgeKind::Solid | EdgeKind::Thick => (None, 1.0_f32),
                EdgeKind::Dashed => (Some("8 6"), 1.0_f32),
                EdgeKind::Invisible => (None, 0.0_f32),
            };

            let stroke_width_attr = if stroke_width_value <= 0.0 {
                "0".to_string()
            } else if (stroke_width_value.fract()).abs() < f32::EPSILON {
                format!("{:.0}", stroke_width_value)
            } else {
                format!("{:.1}", stroke_width_value)
            };

            let dash_attr = dash_pattern
                .map(|pattern| format!(" stroke-dasharray=\"{}\"", pattern))
                .unwrap_or_default();

            let opacity_attr = if (stroke_opacity - 1.0).abs() > f32::EPSILON {
                format!(" stroke-opacity=\"{:.2}\"", stroke_opacity)
            } else {
                String::new()
            };

            let stroke_width_attr_ref = stroke_width_attr.as_str();
            let dash_attr_ref = dash_attr.as_str();
            let opacity_attr_ref = opacity_attr.as_str();

            let marker_start_attr = if arrow_direction.marker_start() {
                " marker-start=\"url(#arrow-start)\""
            } else {
                ""
            };

            let marker_end_attr = if arrow_direction.marker_end() {
                " marker-end=\"url(#arrow-end)\""
            } else {
                ""
            };

            if route.len() == 2 {
                let a = route[0];
                let b = route[1];
                write!(
                    svg,
                    "  <line x1=\"{:.1}\" y1=\"{:.1}\" x2=\"{:.1}\" y2=\"{:.1}\" stroke=\"{}\" stroke-width=\"{}\"{}{}{}{} />\n",
                    a.x,
                    a.y,
                    b.x,
                    b.y,
                    stroke_color,
                    stroke_width_attr_ref,
                    marker_start_attr,
                    marker_end_attr,
                    dash_attr_ref,
                    opacity_attr_ref
                )?;
            } else {
                let points = route
                    .iter()
                    .map(|p| format!("{:.1},{:.1}", p.x, p.y))
                    .collect::<Vec<_>>()
                    .join(" ");
                write!(
                    svg,
                    "  <polyline points=\"{}\" fill=\"none\" stroke=\"{}\" stroke-width=\"{}\"{}{}{}{} />\n",
                    points,
                    stroke_color,
                    stroke_width_attr_ref,
                    marker_start_attr,
                    marker_end_attr,
                    dash_attr_ref,
                    opacity_attr_ref
                )?;
            }

            if let Some(label) = &edge.label {
                let label_center = label_center_for_route(&route);
                let lines = normalize_label_lines(label);

                if lines.is_empty() {
                    continue;
                }

                let (box_width, box_height) = measure_label_box(&lines);
                let rect_x = label_center.x - box_width / 2.0;
                let rect_y = label_center.y - box_height / 2.0;

                write!(
                    svg,
                    "  <g pointer-events=\"none\">\n    <rect x=\"{:.1}\" y=\"{:.1}\" width=\"{:.1}\" height=\"{:.1}\" rx=\"6\" ry=\"6\" fill=\"white\" fill-opacity=\"0.96\" stroke=\"{}\" stroke-width=\"1\" />\n",
                    rect_x, rect_y, box_width, box_height, stroke_color
                )?;

                if lines.len() <= 1 {
                    if let Some(single_line) = lines.first() {
                        write!(
                            svg,
                            "    <text x=\"{:.1}\" y=\"{:.1}\" fill=\"#2d3748\" font-size=\"13\" text-anchor=\"middle\" dominant-baseline=\"middle\" xml:space=\"preserve\">{}</text>\n",
                            label_center.x,
                            label_center.y,
                            escape_xml(single_line)
                        )?;
                    }
                } else {
                    let start_y =
                        label_center.y - EDGE_LABEL_LINE_HEIGHT * (lines.len() as f32 - 1.0) / 2.0;
                    write!(
                        svg,
                        "    <text x=\"{:.1}\" fill=\"#2d3748\" font-size=\"13\" text-anchor=\"middle\">\n",
                        label_center.x
                    )?;
                    for (idx, line_text) in lines.iter().enumerate() {
                        let line_y = start_y + EDGE_LABEL_LINE_HEIGHT * idx as f32;
                        write!(
                            svg,
                            "      <tspan x=\"{:.1}\" y=\"{:.1}\" dominant-baseline=\"middle\">{}</tspan>\n",
                            label_center.x,
                            line_y,
                            escape_xml(line_text)
                        )?;
                    }
                    svg.push_str("    </text>\n");
                }

                svg.push_str("  </g>\n");
            }
            svg.push_str("  </g>\n");
        }
        for id in &self.order {
            let node = self.nodes.get(id).unwrap();

            let position = geometry
                .positions
                .get(id)
                .copied()
                .ok_or_else(|| anyhow!("missing geometry for node '{id}'"))?;

            let mut fill_color = node.shape.default_fill_color().to_string();
            let mut stroke_color = "#2d3748".to_string();
            let mut text_color = "#1a202c".to_string();
            let mut label_fill_override: Option<String> = None;
            let mut image_fill_override: Option<String> = None;

            if let Some(overrides) = overrides {
                if let Some(style) = overrides.node_styles.get(id) {
                    if let Some(fill) = &style.fill {
                        fill_color = fill.clone();
                    }
                    if let Some(stroke) = &style.stroke {
                        stroke_color = stroke.clone();
                    }
                    if let Some(text) = &style.text {
                        text_color = text.clone();
                    }
                    if let Some(label_fill) = &style.label_fill {
                        label_fill_override = Some(label_fill.clone());
                    }
                    if let Some(image_fill) = &style.image_fill {
                        image_fill_override = Some(image_fill.clone());
                    }
                }
            }

            let base_fill_color = fill_color.clone();
            let has_image = node.image.is_some();
            let image_fill_color = if has_image {
                image_fill_override
                    .clone()
                    .unwrap_or_else(|| "#ffffff".to_string())
            } else {
                image_fill_override
                    .clone()
                    .unwrap_or_else(|| base_fill_color.clone())
            };
            let label_fill_color = if has_image {
                label_fill_override
                    .clone()
                    .unwrap_or_else(|| base_fill_color.clone())
            } else {
                label_fill_override
                    .clone()
                    .unwrap_or_else(|| image_fill_color.clone())
            };

            write!(svg, "  <g class=\"node\" data-id=\"{}\">\n", escape_xml(id))?;

            node.shape.render_svg_shape(
                &mut svg,
                position,
                node.width,
                node.height,
                &image_fill_color,
                &stroke_color,
            )?;

            let lines = normalize_label_lines(&node.label);
            let mut label_area_height = 0.0_f32;

            if let Some(image) = &node.image {
                let label_line_count = lines.len().max(1);
                label_area_height =
                    NODE_LABEL_HEIGHT.max(label_line_count as f32 * NODE_TEXT_LINE_HEIGHT);
                let padding = image.padding.max(0.0);
                let available_height = (node.height - label_area_height - padding * 2.0).max(0.0);
                let available_width = (node.width - padding * 2.0).max(0.0);

                let clip_id = svg_safe_id("oxdraw-node-clip-", id);
                if label_area_height > 0.0 {
                    let label_top = position.y - node.height / 2.0;
                    let label_left = position.x - node.width / 2.0;
                    write!(
                        svg,
                        "  <rect x=\"{:.1}\" y=\"{:.1}\" width=\"{:.1}\" height=\"{:.1}\" fill=\"{}\" clip-path=\"url(#{})\" />\n",
                        label_left,
                        label_top,
                        node.width,
                        label_area_height,
                        escape_xml(&label_fill_color),
                        clip_id
                    )?;
                }
                let encoded = BASE64_STANDARD.encode(&image.data);
                let data_uri = format!("data:{};base64,{}", image.mime_type, encoded);
                if available_height > 0.5 {
                    let image_top = position.y - node.height / 2.0 + label_area_height + padding;
                    let image_left = position.x - node.width / 2.0 + padding;
                    write!(
                        svg,
                        "  <image x=\"{:.1}\" y=\"{:.1}\" width=\"{:.1}\" height=\"{:.1}\" href=\"{}\" xlink:href=\"{}\" clip-path=\"url(#{})\" preserveAspectRatio=\"xMidYMid slice\" />\n",
                        image_left,
                        image_top,
                        available_width.max(0.5),
                        available_height,
                        data_uri,
                        data_uri,
                        clip_id
                    )?;
                }
                node.shape.render_svg_outline(
                    &mut svg,
                    position,
                    node.width,
                    node.height,
                    &stroke_color,
                )?;
            }

            if !lines.is_empty() {
                if node.image.is_some() {
                    let text_anchor_x = position.x;
                    if lines.len() == 1 {
                        let baseline = position.y - node.height / 2.0 + label_area_height / 2.0;
                        write!(
                            svg,
                            "  <text x=\"{:.1}\" y=\"{:.1}\" fill=\"{}\" font-size=\"14\" text-anchor=\"middle\" dominant-baseline=\"middle\">{}</text>\n",
                            text_anchor_x,
                            baseline,
                            text_color,
                            escape_xml(&lines[0])
                        )?;
                    } else {
                        let total_text_height = NODE_TEXT_LINE_HEIGHT * lines.len() as f32;
                        let label_top = position.y - node.height / 2.0;
                        let start_y = label_top
                            + (label_area_height - total_text_height) / 2.0
                            + NODE_TEXT_LINE_HEIGHT / 2.0;
                        write!(
                            svg,
                            "  <text x=\"{:.1}\" fill=\"{}\" font-size=\"14\" text-anchor=\"middle\">\n",
                            text_anchor_x, text_color
                        )?;
                        for (idx, line_text) in lines.iter().enumerate() {
                            let line_y = start_y + NODE_TEXT_LINE_HEIGHT * idx as f32;
                            write!(
                                svg,
                                "    <tspan x=\"{:.1}\" y=\"{:.1}\" dominant-baseline=\"middle\">{}</tspan>\n",
                                text_anchor_x,
                                line_y,
                                escape_xml(line_text)
                            )?;
                        }
                        svg.push_str("  </text>\n");
                    }
                } else {
                    let mut text_x = position.x;
                    if let Some(path) = icons::for_label(node.shape, &lines, node.width) {
                        // Use existing padding to keep routes and saved positions fixed.
                        let left = position.x - node.width / 2.0 + 12.0;
                        let top = position.y - 9.0;
                        writeln!(
                            svg,
                            r#"  <path class="node-icon" aria-hidden="true" transform="translate({left:.1} {top:.1}) scale(0.75)" d="{path}" fill="none" stroke="{stroke_color}" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" />"#
                        )?;
                        text_x += 12.0;
                    }
                    if lines.len() == 1 {
                        write!(
                            svg,
                            "  <text x=\"{:.1}\" y=\"{:.1}\" fill=\"{}\" font-size=\"14\" text-anchor=\"middle\" dominant-baseline=\"middle\">{}</text>\n",
                            text_x,
                            position.y,
                            text_color,
                            escape_xml(&lines[0])
                        )?;
                    } else {
                        let start_y =
                            position.y - NODE_TEXT_LINE_HEIGHT * (lines.len() as f32 - 1.0) / 2.0;
                        write!(
                            svg,
                            "  <text x=\"{:.1}\" fill=\"{}\" font-size=\"14\" text-anchor=\"middle\">\n",
                            text_x, text_color
                        )?;
                        for (idx, line_text) in lines.iter().enumerate() {
                            let line_y = start_y + NODE_TEXT_LINE_HEIGHT * idx as f32;
                            write!(
                                svg,
                                "    <tspan x=\"{:.1}\" y=\"{:.1}\" dominant-baseline=\"middle\">{}</tspan>\n",
                                text_x,
                                line_y,
                                escape_xml(line_text)
                            )?;
                        }
                        svg.push_str("  </text>\n");
                    }
                }
            }
            svg.push_str("  </g>\n");
        }

        svg.push_str("</svg>\n");
        Ok(svg)
    }

    pub fn render_png(
        &self,
        background: &str,
        overrides: Option<&LayoutOverrides>,
        scale: f32,
    ) -> Result<Vec<u8>> {
        self.render_png_with_margin(background, overrides, scale, LAYOUT_MARGIN)
    }

    /// Like `render_png`, with `margin` pixels of empty space around the diagram.
    /// The margin is scaled too.
    pub fn render_png_with_margin(
        &self,
        background: &str,
        overrides: Option<&LayoutOverrides>,
        scale: f32,
        margin: f32,
    ) -> Result<Vec<u8>> {
        if scale <= 0.0 {
            bail!("scale must be greater than zero when rendering PNG output");
        }

        let svg = self.render_svg_with_margin(background, overrides, margin)?;

        let mut options = resvg::usvg::Options::default();
        options.font_family = "Inter".to_string();
        options.fontdb_mut().load_system_fonts();

        let tree = resvg::usvg::Tree::from_str(&svg, &options)
            .map_err(|err| anyhow!("failed to parse generated SVG for PNG export: {err}"))?;

        let size = tree.size().to_int_size();
        let width = size.width();
        let height = size.height();

        let scaled_width = ((width as f32) * scale).ceil();
        let scaled_height = ((height as f32) * scale).ceil();

        if !scaled_width.is_finite() || !scaled_height.is_finite() {
            bail!("scaled dimensions are not finite; try a smaller scale factor");
        }

        if scaled_width < 1.0 || scaled_height < 1.0 {
            bail!("scaled dimensions collapsed below 1px; try a larger scale factor");
        }

        if scaled_width > u32::MAX as f32 || scaled_height > u32::MAX as f32 {
            bail!("scaled dimensions exceed supported limits; try a smaller scale factor");
        }

        let scaled_width = scaled_width as u32;
        let scaled_height = scaled_height as u32;

        let mut pixmap = Pixmap::new(scaled_width, scaled_height).ok_or_else(|| {
            anyhow!("failed to allocate {scaled_width}x{scaled_height} surface for PNG export")
        })?;

        let transform = Transform::from_scale(scale, scale);
        resvg::render(&tree, transform, &mut pixmap.as_mut());

        let png_data = pixmap
            .encode_png()
            .map_err(|err| anyhow!("failed to encode PNG output: {err}"))?;

        Ok(png_data)
    }

    fn render_gantt_svg(
        &self,
        gantt: &GanttData,
        background: &str,
        overrides: Option<&LayoutOverrides>,
    ) -> Result<String> {
        let gantt_overrides = overrides.map(|ov| &ov.gantt);
        let gantt_styles = gantt_overrides.map(|ov| &ov.style);

        let row_fill_even = gantt_styles
            .and_then(|style| style.row_fill_even.as_deref())
            .unwrap_or("#eff6ff");
        let row_fill_odd = gantt_styles
            .and_then(|style| style.row_fill_odd.as_deref())
            .unwrap_or("#dbeafe");
        let default_task_fill = gantt_styles
            .and_then(|style| style.task_fill.as_deref())
            .unwrap_or("#2563eb");
        let default_milestone_fill = gantt_styles
            .and_then(|style| style.milestone_fill.as_deref())
            .unwrap_or("#1d4ed8");
        let default_task_text = gantt_styles
            .and_then(|style| style.task_text.as_deref())
            .unwrap_or("#ffffff");
        let default_milestone_text = gantt_styles
            .and_then(|style| style.milestone_text.as_deref())
            .unwrap_or("#111827");

        let effective_task_ranges: Vec<(f64, f64)> = gantt
            .tasks
            .iter()
            .map(|task| {
                let mut start = task.start_day;
                let mut end = task.end_day;
                if let Some(task_override) = gantt_overrides.and_then(|ov| ov.tasks.get(&task.id)) {
                    if let Some(override_start) = task_override.start_day {
                        start = override_start;
                    }
                    if let Some(override_end) = task_override.end_day {
                        end = override_end;
                    }
                }
                if end <= start {
                    end = start + 0.001;
                }
                (start, end)
            })
            .collect();

        let mut min_start = f64::INFINITY;
        let mut max_end = f64::NEG_INFINITY;
        for (start_day, end_day) in &effective_task_ranges {
            min_start = min_start.min(*start_day);
            max_end = max_end.max(*end_day);
        }

        if !min_start.is_finite() || !max_end.is_finite() {
            bail!("gantt diagram does not contain timeline data");
        }

        if (max_end - min_start).abs() < f64::EPSILON {
            max_end = min_start + 1.0;
        }

        let section_label_width = 160.0_f32;
        let right_padding = 40.0_f32;
        let top_margin = 68.0_f32;
        let bottom_margin = 80.0_f32;
        let row_height = 40.0_f32;
        let bar_height = 20.0_f32;
        let timeline_width = 1200.0_f32;

        let total_rows = gantt.tasks.len().max(1) as f32;
        let content_height = total_rows * row_height;
        let width = section_label_width + timeline_width + right_padding;
        let height = top_margin + content_height + bottom_margin;

        let axis_left = section_label_width;
        let axis_top = top_margin - 14.0;
        let axis_bottom = top_margin + content_height;

        let x_for_day = |day: f64| -> f32 {
            let ratio = ((day - min_start) / (max_end - min_start)).clamp(0.0, 1.0);
            axis_left + (timeline_width as f64 * ratio) as f32
        };

        let mut svg = String::new();
        write!(
            svg,
            r##"<?xml version="1.0" encoding="UTF-8"?>
<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="{:.0}" height="{:.0}" viewBox="0 0 {:.0} {:.0}" font-family="Inter, system-ui, sans-serif">
  <rect width="100%" height="100%" fill="{}" />
"##,
            width,
            height,
            width,
            height,
            escape_xml(background),
        )?;

        if let Some(title) = &gantt.title {
            write!(
                svg,
                "  <text x=\"{:.1}\" y=\"36\" fill=\"#1a202c\" font-size=\"20\" font-weight=\"700\" text-anchor=\"middle\">{}</text>\n",
                width / 2.0,
                escape_xml(title)
            )?;
        }

        let mut section_bounds: HashMap<usize, (f32, f32)> = HashMap::new();
        for (row_idx, task) in gantt.tasks.iter().enumerate() {
            let row_top = top_margin + row_idx as f32 * row_height;
            let row_bottom = row_top + row_height;
            section_bounds
                .entry(task.section_index)
                .and_modify(|bound| {
                    bound.0 = bound.0.min(row_top);
                    bound.1 = bound.1.max(row_bottom);
                })
                .or_insert((row_top, row_bottom));
        }

        for (section_idx, section_name) in gantt.sections.iter().enumerate() {
            let Some((top, bottom)) = section_bounds.get(&section_idx).copied() else {
                continue;
            };
            write!(
                svg,
                "  <rect x=\"0\" y=\"{:.1}\" width=\"{:.1}\" height=\"{:.1}\" fill=\"{}\" />\n",
                top,
                width,
                (bottom - top).max(row_height),
                if section_idx % 2 == 0 {
                    row_fill_even
                } else {
                    row_fill_odd
                },
            )?;
            write!(
                svg,
                "  <text x=\"16\" y=\"{:.1}\" fill=\"#1f2937\" font-size=\"14\" font-weight=\"600\" dominant-baseline=\"middle\">{}</text>\n",
                (top + bottom) / 2.0,
                escape_xml(section_name)
            )?;
        }

        for row_idx in 0..gantt.tasks.len() {
            let row_top = top_margin + row_idx as f32 * row_height;
            write!(
                svg,
                "  <rect x=\"{:.1}\" y=\"{:.1}\" width=\"{:.1}\" height=\"{:.1}\" fill=\"{}\" />\n",
                axis_left,
                row_top,
                timeline_width,
                row_height,
                if row_idx % 2 == 0 {
                    row_fill_even
                } else {
                    row_fill_odd
                },
            )?;
        }

        let ticks = 8_usize;
        for idx in 0..=ticks {
            let ratio = idx as f64 / ticks as f64;
            let day = min_start + (max_end - min_start) * ratio;
            let x = axis_left + timeline_width * ratio as f32;
            write!(
                svg,
                "  <line x1=\"{:.1}\" y1=\"{:.1}\" x2=\"{:.1}\" y2=\"{:.1}\" stroke=\"#cbd5e1\" stroke-width=\"1\" />\n",
                x, axis_top, x, axis_bottom
            )?;
            write!(
                svg,
                "  <text x=\"{:.1}\" y=\"{:.1}\" fill=\"#64748b\" font-size=\"16\" text-anchor=\"middle\">{}</text>\n",
                x,
                axis_bottom + 32.0,
                escape_xml(&format_gantt_tick(day, &gantt.date_format))
            )?;
        }

        for (row_idx, task) in gantt.tasks.iter().enumerate() {
            let row_top = top_margin + row_idx as f32 * row_height;
            let bar_y = row_top + (row_height - bar_height) / 2.0;
            let (start_day, end_day) = effective_task_ranges[row_idx];
            let start_x = x_for_day(start_day);
            let end_x = x_for_day(end_day);
            let bar_width = (end_x - start_x).max(8.0);
            let node_style = overrides.and_then(|ov| ov.node_styles.get(&task.id));
            let fill_color = node_style
                .and_then(|style| style.fill.as_deref())
                .unwrap_or(if task.milestone {
                    default_milestone_fill
                } else {
                    default_task_fill
                });
            let text_color = node_style
                .and_then(|style| style.text.as_deref())
                .unwrap_or(if task.milestone {
                    default_milestone_text
                } else {
                    default_task_text
                });
            let stroke_color = node_style
                .and_then(|style| style.stroke.as_deref())
                .unwrap_or("#ffffff");

            write!(
                svg,
                "  <g class=\"gantt-task\" data-task-id=\"{}\">\n",
                escape_xml(&task.id)
            )?;

            if task.milestone {
                let cx = start_x + bar_width / 2.0;
                let cy = bar_y + bar_height / 2.0;
                let half = bar_height * 0.42;
                write!(
                    svg,
                    "    <polygon class=\"gantt-handle\" data-drag-kind=\"milestone\" points=\"{:.1},{:.1} {:.1},{:.1} {:.1},{:.1} {:.1},{:.1}\" fill=\"{}\" stroke=\"{}\" stroke-width=\"2\" />\n",
                    cx,
                    cy - half,
                    cx + half,
                    cy,
                    cx,
                    cy + half,
                    cx - half,
                    cy,
                    escape_xml(fill_color),
                    escape_xml(stroke_color),
                )?;
                let right_x = cx + half + 8.0;
                let left_x = cx - half - 8.0;
                let estimated_width = (task.label.chars().count() as f32) * 7.0;
                let fits_right = right_x + estimated_width <= width - 8.0;
                let (label_x, anchor) = if fits_right {
                    (right_x, "start")
                } else if left_x - estimated_width >= 8.0 {
                    (left_x, "end")
                } else {
                    ((cx + half + 4.0).min(width - 8.0), "start")
                };
                write!(
                    svg,
                    "    <text x=\"{:.1}\" y=\"{:.1}\" fill=\"{}\" font-size=\"14\" text-anchor=\"{}\" dominant-baseline=\"middle\">{}</text>\n",
                    label_x,
                    cy,
                    escape_xml(text_color),
                    anchor,
                    escape_xml(&task.label)
                )?;
            } else {
                write!(
                    svg,
                    "    <rect class=\"gantt-handle\" data-drag-kind=\"move\" x=\"{:.1}\" y=\"{:.1}\" width=\"{:.1}\" height=\"{:.1}\" rx=\"4\" ry=\"4\" fill=\"{}\" stroke=\"{}\" stroke-width=\"2\" />\n",
                    start_x,
                    bar_y,
                    bar_width,
                    bar_height,
                    escape_xml(fill_color),
                    escape_xml(stroke_color)
                )?;
                write!(
                    svg,
                    "    <text x=\"{:.1}\" y=\"{:.1}\" fill=\"{}\" font-size=\"13\" text-anchor=\"middle\" dominant-baseline=\"middle\">{}</text>\n",
                    start_x + bar_width / 2.0,
                    bar_y + bar_height / 2.0,
                    escape_xml(text_color),
                    escape_xml(&task.label)
                )?;
                write!(
                    svg,
                    "    <rect class=\"gantt-handle\" data-drag-kind=\"resize-start\" x=\"{:.1}\" y=\"{:.1}\" width=\"8\" height=\"{:.1}\" fill=\"transparent\" />\n    <rect class=\"gantt-handle\" data-drag-kind=\"resize-end\" x=\"{:.1}\" y=\"{:.1}\" width=\"8\" height=\"{:.1}\" fill=\"transparent\" />\n",
                    start_x - 4.0,
                    bar_y - 2.0,
                    bar_height + 4.0,
                    start_x + bar_width - 4.0,
                    bar_y - 2.0,
                    bar_height + 4.0
                )?;
            }
            svg.push_str("  </g>\n");
        }

        svg.push_str("</svg>\n");
        Ok(svg)
    }

    pub fn layout(&self, overrides: Option<&LayoutOverrides>) -> Result<LayoutComputation> {
        let tree_components = self.tree_components();
        let mut auto = self.compute_auto_layout(tree_components.as_deref());
        let tree_subgraphs = self.align_subgraph_trees(&mut auto.positions);
        self.separate_subgraphs(
            &mut auto.positions,
            tree_components.is_some(),
            &tree_subgraphs,
        );
        auto.size = compute_canvas_size_for_positions(&auto.positions, &self.nodes);
        let mut final_positions = auto.positions.clone();

        if let Some(overrides) = overrides {
            for (id, point) in &overrides.nodes {
                if final_positions.contains_key(id) {
                    final_positions.insert(id.clone(), *point);
                }
            }
        }

        let auto_routes = self.compute_routes(&auto.positions, None)?;
        let final_routes = self.compute_routes(&final_positions, overrides)?;

        Ok(LayoutComputation {
            auto_positions: auto.positions,
            auto_routes,
            auto_size: auto.size,
            final_positions,
            final_routes,
        })
    }

    fn compute_auto_layout(&self, tree_components: Option<&[Vec<String>]>) -> AutoLayout {
        if self.order.is_empty() {
            let size = CanvasSize {
                width: START_OFFSET * 2.0 + NODE_WIDTH,
                height: START_OFFSET * 2.0 + NODE_HEIGHT,
            };
            return AutoLayout {
                positions: HashMap::new(),
                size,
            };
        }

        let top_down = matches!(self.direction, Direction::TopDown | Direction::BottomTop);
        let mut levels: HashMap<String, usize> =
            self.nodes.keys().cloned().map(|id| (id, 0_usize)).collect();

        let mut indegree: HashMap<String, usize> =
            self.nodes.keys().cloned().map(|id| (id, 0_usize)).collect();
        let mut outgoing = indegree.clone();

        for edge in &self.edges {
            *indegree.entry(edge.to.clone()).or_insert(0) += 1;
            *outgoing.entry(edge.from.clone()).or_insert(0) += 1;
        }
        let mut incoming = indegree.clone();

        let mut queue: VecDeque<String> = VecDeque::new();
        for id in &self.order {
            if indegree.get(id).copied().unwrap_or(0) == 0 {
                queue.push_back(id.clone());
            }
        }

        let mut visited: HashSet<String> = HashSet::new();

        while let Some(node_id) = queue.pop_front() {
            visited.insert(node_id.clone());
            let node_level = *levels.get(&node_id).unwrap_or(&0);

            for edge in self.edges.iter().filter(|edge| edge.from == node_id) {
                let target_id = edge.to.clone();
                let entry = levels.entry(target_id.clone()).or_insert(0);
                if *entry < node_level + 1 {
                    *entry = node_level + 1;
                }

                if let Some(degree) = indegree.get_mut(&target_id) {
                    if *degree > 0 {
                        *degree -= 1;
                        if *degree == 0 {
                            queue.push_back(target_id.clone());
                        }
                    }
                }
            }
        }

        if visited.len() != self.nodes.len() {
            for id in &self.order {
                if visited.contains(id) {
                    continue;
                }
                let mut max_parent = 0_usize;
                let mut has_parent = false;
                for edge in self.edges.iter().filter(|edge| edge.to == *id) {
                    has_parent = true;
                    let parent_level = *levels.get(&edge.from).unwrap_or(&0);
                    max_parent = max_parent.max(parent_level + 1);
                }
                levels.insert(id.clone(), if has_parent { max_parent } else { 0 });
            }
        }

        let mut layers_map: BTreeMap<usize, Vec<String>> = BTreeMap::new();
        for id in &self.order {
            let level = *levels.get(id).unwrap_or(&0);
            layers_map.entry(level).or_default().push(id.clone());
        }

        let mut layers: Vec<Vec<String>> = layers_map.into_values().collect();
        let mut rank = HashMap::new();
        for layer in &mut layers {
            layer.sort_by_key(|id| {
                self.edges
                    .iter()
                    .filter(|edge| edge.to == *id)
                    .filter_map(|edge| rank.get(&edge.from))
                    .min()
            });
            rank.extend(layer.iter().cloned().zip(0..));
        }
        let level_count = layers.len().max(1);
        let max_node_height = self
            .nodes
            .values()
            .map(|node| node.height)
            .fold(NODE_HEIGHT, f32::max);
        let vertical_step = NODE_SPACING.max(max_node_height + EDGE_COLLISION_MARGIN * 4.0);

        let mut positions = HashMap::new();

        let (width, height) = match self.direction {
            Direction::TopDown | Direction::BottomTop => {
                let base_horizontal_gap =
                    (NODE_SPACING - NODE_WIDTH).max(if self.subgraphs.is_empty() {
                        EDGE_COLLISION_MARGIN * 2.0
                    } else {
                        SUBGRAPH_PADDING
                    });
                let inner_height = max_node_height + vertical_step * ((level_count - 1) as f32);

                let mut layer_centers: Vec<Vec<(String, f32)>> = Vec::with_capacity(layers.len());
                let mut layer_widths: Vec<f32> = Vec::with_capacity(layers.len());

                for layer in &layers {
                    if layer.is_empty() {
                        layer_centers.push(Vec::new());
                        layer_widths.push(0.0);
                        continue;
                    }

                    let mut centers = Vec::with_capacity(layer.len());
                    let mut current = 0.0_f32;
                    let mut prev_width = 0.0_f32;

                    for (idx, id) in layer.iter().enumerate() {
                        let width = self
                            .nodes
                            .get(id)
                            .map(|node| node.width)
                            .unwrap_or(NODE_WIDTH)
                            .max(NODE_WIDTH);
                        let half = width / 2.0;
                        if idx == 0 {
                            current = half;
                        } else {
                            current += prev_width / 2.0 + base_horizontal_gap + half;
                        }
                        centers.push((id.clone(), current));
                        prev_width = width;
                    }

                    let last_center = centers.last().map(|entry| entry.1).unwrap_or(0.0);
                    let last_width = layer
                        .last()
                        .and_then(|id| self.nodes.get(id))
                        .map(|node| node.width)
                        .unwrap_or(NODE_WIDTH)
                        .max(NODE_WIDTH);
                    let layer_width = last_center + last_width / 2.0;

                    layer_centers.push(centers);
                    layer_widths.push(layer_width.max(NODE_WIDTH));
                }

                let inner_width = layer_widths.iter().copied().fold(NODE_WIDTH, f32::max);
                let width = inner_width + START_OFFSET * 2.0;
                let height = inner_height + START_OFFSET * 2.0;

                let vertical_span = vertical_step * ((level_count - 1) as f32);
                let start_y = START_OFFSET + (inner_height - vertical_span) / 2.0;

                for (idx, centers) in layer_centers.iter().enumerate() {
                    let layer_width = layer_widths[idx];
                    let offset_x = START_OFFSET + (inner_width - layer_width) / 2.0;
                    let row_index = if matches!(self.direction, Direction::BottomTop) {
                        level_count - 1 - idx
                    } else {
                        idx
                    } as f32;
                    let y = start_y + row_index * vertical_step;

                    for (id, rel_x) in centers {
                        positions.insert(
                            id.clone(),
                            Point {
                                x: offset_x + rel_x,
                                y,
                            },
                        );
                    }
                }

                (width, height)
            }
            Direction::LeftRight | Direction::RightLeft => {
                let base_horizontal_gap =
                    (NODE_SPACING - NODE_WIDTH).max(EDGE_COLLISION_MARGIN * 2.0);
                let base_vertical_gap =
                    (NODE_SPACING - NODE_HEIGHT).max(EDGE_COLLISION_MARGIN * 2.0);

                let mut column_widths = Vec::with_capacity(level_count);
                for layer in &layers {
                    let mut max_width = NODE_WIDTH;
                    for id in layer {
                        let width = self
                            .nodes
                            .get(id)
                            .map(|node| node.width)
                            .unwrap_or(NODE_WIDTH);
                        if width > max_width {
                            max_width = width;
                        }
                    }
                    column_widths.push(max_width);
                }

                let mut column_centers = Vec::with_capacity(level_count);
                let mut current = 0.0_f32;
                for (idx, width) in column_widths.iter().enumerate() {
                    let half = width / 2.0;
                    if idx == 0 {
                        current = half;
                    } else {
                        let prev_width = column_widths[idx - 1];
                        current += prev_width / 2.0 + base_horizontal_gap + half;
                    }
                    column_centers.push(current);
                }

                let total_width = if column_centers.is_empty() {
                    NODE_WIDTH
                } else {
                    let last_center = *column_centers.last().unwrap();
                    let last_width = *column_widths.last().unwrap_or(&NODE_WIDTH);
                    last_center + last_width / 2.0
                };
                let inner_width = total_width.max(NODE_WIDTH);
                let width = inner_width + START_OFFSET * 2.0;

                let mut column_layouts = Vec::with_capacity(level_count);
                let mut column_heights = Vec::with_capacity(level_count);

                for layer in &layers {
                    if layer.is_empty() {
                        column_layouts.push(Vec::new());
                        column_heights.push(0.0);
                        continue;
                    }

                    let mut centers = Vec::with_capacity(layer.len());
                    let mut current_y = 0.0_f32;
                    let mut prev_height = 0.0_f32;

                    for (idx, id) in layer.iter().enumerate() {
                        let height = self
                            .nodes
                            .get(id)
                            .map(|node| node.height)
                            .unwrap_or(NODE_HEIGHT);
                        let half = height / 2.0;
                        if idx == 0 {
                            current_y = half;
                        } else {
                            current_y += prev_height / 2.0 + base_vertical_gap + half;
                        }
                        centers.push((id.clone(), current_y));
                        prev_height = height;
                    }

                    let last_center = centers.last().map(|entry| entry.1).unwrap_or(0.0);
                    let last_height = layer
                        .last()
                        .and_then(|id| self.nodes.get(id))
                        .map(|node| node.height)
                        .unwrap_or(NODE_HEIGHT);
                    let column_height = last_center + last_height / 2.0;

                    column_layouts.push(centers);
                    column_heights.push(column_height.max(NODE_HEIGHT));
                }

                let inner_height = column_heights.iter().copied().fold(NODE_HEIGHT, f32::max);
                let height = inner_height + START_OFFSET * 2.0;

                for (idx, centers) in column_layouts.iter().enumerate() {
                    let column_index = if matches!(self.direction, Direction::RightLeft) {
                        level_count - 1 - idx
                    } else {
                        idx
                    };
                    let x = START_OFFSET + column_centers[column_index];
                    let column_height = column_heights[idx];
                    let offset_y = START_OFFSET + (inner_height - column_height) / 2.0;

                    for (id, rel_y) in centers {
                        positions.insert(
                            id.clone(),
                            Point {
                                x,
                                y: offset_y + rel_y,
                            },
                        );
                    }
                }

                (width, height)
            }
        };

        if let Some(components) = tree_components {
            if !self.align_directed_forest(&self.order, &mut positions, false) {
                self.align_tree_components(
                    &layers,
                    &components,
                    &incoming,
                    &outgoing,
                    &mut positions,
                );
            }
        } else {
            for edge in &self.edges {
                if top_down && levels[&edge.from] >= levels[&edge.to] {
                    incoming.entry(edge.to.clone()).and_modify(|n| *n -= 1);
                    outgoing.entry(edge.from.clone()).and_modify(|n| *n -= 1);
                }
            }

            for edge in &self.edges {
                if outgoing[&edge.from] == 1 && incoming[&edge.to] == 1 {
                    let parent = positions[&edge.from];
                    let mut target = positions[&edge.to];
                    match self.direction {
                        Direction::TopDown | Direction::BottomTop => target.x = parent.x,
                        Direction::LeftRight | Direction::RightLeft => target.y = parent.y,
                    }
                    if self.position_clear(&edge.to, target, &positions, true) {
                        positions.insert(edge.to.clone(), target);
                    }
                }
            }
        }

        AutoLayout {
            positions,
            size: CanvasSize { width, height },
        }
    }

    fn align_subgraph_trees(&self, positions: &mut HashMap<String, Point>) -> HashSet<String> {
        fn visit(
            diagram: &Diagram,
            subgraph: &Subgraph,
            positions: &mut HashMap<String, Point>,
            aligned: &mut HashSet<String>,
        ) {
            for child in &subgraph.children {
                visit(diagram, child, positions, aligned);
            }
            let members = subgraph_nodes(subgraph);
            let ordered: Vec<_> = diagram
                .order
                .iter()
                .filter(|id| members.contains(*id))
                .cloned()
                .collect();
            if diagram.align_directed_forest(&ordered, positions, true) {
                aligned.insert(subgraph.id.clone());
            }
        }

        let mut aligned = HashSet::new();
        for subgraph in &self.subgraphs {
            visit(self, subgraph, positions, &mut aligned);
        }
        aligned
    }

    fn align_directed_forest(
        &self,
        members: &[String],
        positions: &mut HashMap<String, Point>,
        reflow_depth: bool,
    ) -> bool {
        if members.is_empty() {
            return false;
        }
        let scope: HashSet<_> = members.iter().map(String::as_str).collect();
        let mut children: HashMap<&str, Vec<&str>> =
            members.iter().map(|id| (id.as_str(), Vec::new())).collect();
        let mut indegree: HashMap<&str, usize> =
            members.iter().map(|id| (id.as_str(), 0)).collect();
        for edge in &self.edges {
            if scope.contains(edge.from.as_str()) && scope.contains(edge.to.as_str()) {
                let degree = indegree.get_mut(edge.to.as_str()).unwrap();
                *degree += 1;
                if *degree > 1 || edge.from == edge.to {
                    return false;
                }
                children
                    .get_mut(edge.from.as_str())
                    .unwrap()
                    .push(edge.to.as_str());
            }
        }
        let roots: Vec<_> = members
            .iter()
            .map(String::as_str)
            .filter(|id| indegree[id] == 0)
            .collect();
        if roots.is_empty() {
            return false;
        }

        let top_down = matches!(self.direction, Direction::TopDown | Direction::BottomTop);
        let cross_gap = (NODE_SPACING - if top_down { NODE_WIDTH } else { NODE_HEIGHT })
            .max(EDGE_COLLISION_MARGIN * 2.0);
        let mut widths = HashMap::new();
        for root in &roots {
            measure_subtree(root, &children, &mut widths);
        }
        if widths.len() != members.len() {
            return false;
        }

        let cross = |point: Point| if top_down { point.x } else { point.y };
        let anchor = if roots.len() == 1 {
            cross(positions[roots[0]])
        } else {
            let (min, max) =
                members
                    .iter()
                    .fold((f32::INFINITY, f32::NEG_INFINITY), |(min, max), id| {
                        let center = cross(positions[id]);
                        let node = &self.nodes[id];
                        let half = if top_down { node.width } else { node.height } / 2.0;
                        (min.min(center - half), max.max(center + half))
                    });
            (min + max) / 2.0
        };
        let forest_width = roots.iter().map(|root| widths[root]).sum::<f32>();
        let mut cursor = -forest_width / 2.0;
        let mut slots = HashMap::new();
        for root in &roots {
            let width = widths[root];
            place_subtree(
                root,
                cursor + width / 2.0,
                0,
                &children,
                &widths,
                &mut slots,
            );
            cursor += width;
        }

        let mut rows: BTreeMap<_, Vec<_>> = BTreeMap::new();
        for (id, (slot, depth)) in &slots {
            rows.entry(*depth).or_default().push((*id, *slot));
        }
        let scale = rows
            .values_mut()
            .flat_map(|row| {
                row.sort_by(|a, b| a.1.total_cmp(&b.1));
                row.windows(2)
            })
            .map(|pair| {
                let size = |id: &str| {
                    let node = &self.nodes[id];
                    if top_down { node.width } else { node.height }
                };
                (size(pair[0].0) / 2.0 + cross_gap + size(pair[1].0) / 2.0)
                    / (pair[1].1 - pair[0].1)
            })
            .fold(NODE_SPACING, f32::max);

        let mut levels = Vec::new();
        if reflow_depth {
            let max_depth = slots.values().map(|(_, depth)| *depth).max().unwrap_or(0);
            let mut sizes = vec![0.0_f32; max_depth + 1];
            for (id, (_, depth)) in &slots {
                let node = &self.nodes[*id];
                sizes[*depth] = sizes[*depth].max(if top_down { node.height } else { node.width });
            }
            let gap = (NODE_SPACING - if top_down { NODE_HEIGHT } else { NODE_WIDTH })
                .max(EDGE_COLLISION_MARGIN * 2.0);
            let main = |point: Point| if top_down { point.y } else { point.x };
            let direction = if matches!(self.direction, Direction::BottomTop | Direction::RightLeft)
            {
                -1.0
            } else {
                1.0
            };
            levels.push(
                roots.iter().map(|id| main(positions[*id])).sum::<f32>() / roots.len() as f32,
            );
            for depth in 1..=max_depth {
                levels.push(
                    levels[depth - 1]
                        + direction * (sizes[depth - 1] / 2.0 + gap + sizes[depth] / 2.0),
                );
            }
        }
        for (id, (cross, depth)) in slots {
            let position = positions.get_mut(id).unwrap();
            let cross = anchor + cross * scale;
            if top_down {
                position.x = cross;
                if reflow_depth {
                    position.y = levels[depth];
                }
            } else {
                position.y = cross;
                if reflow_depth {
                    position.x = levels[depth];
                }
            }
        }
        true
    }

    fn tree_components(&self) -> Option<Vec<Vec<String>>> {
        let mut adjacent: HashMap<&str, Vec<&str>> = self
            .nodes
            .keys()
            .map(|id| (id.as_str(), Vec::new()))
            .collect();
        let mut pairs = HashSet::new();
        for edge in &self.edges {
            let pair = if edge.from < edge.to {
                (edge.from.as_str(), edge.to.as_str())
            } else {
                (edge.to.as_str(), edge.from.as_str())
            };
            if pair.0 == pair.1 || !pairs.insert(pair) {
                return None;
            }
            adjacent.get_mut(pair.0)?.push(pair.1);
            adjacent.get_mut(pair.1)?.push(pair.0);
        }

        let mut seen = HashSet::new();
        let mut components = Vec::new();
        for root in &self.order {
            if !seen.insert(root.as_str()) {
                continue;
            }
            let mut component = Vec::new();
            let mut stack = vec![root.as_str()];
            let mut degree_sum = 0;
            while let Some(id) = stack.pop() {
                component.push(id.to_string());
                degree_sum += adjacent[id].len();
                for &neighbor in &adjacent[id] {
                    if seen.insert(neighbor) {
                        stack.push(neighbor);
                    }
                }
            }
            if degree_sum / 2 + 1 != component.len() {
                return None;
            }
            components.push(component);
        }
        Some(components)
    }

    fn align_tree_components(
        &self,
        layers: &[Vec<String>],
        components: &[Vec<String>],
        incoming: &HashMap<String, usize>,
        outgoing: &HashMap<String, usize>,
        positions: &mut HashMap<String, Point>,
    ) {
        let top_down = matches!(self.direction, Direction::TopDown | Direction::BottomTop);
        let cross_size = |id: &str| {
            let node = &self.nodes[id];
            if top_down { node.width } else { node.height }
        };
        let base_gap = if top_down {
            (NODE_SPACING - NODE_WIDTH).max(EDGE_COLLISION_MARGIN * 2.0)
        } else {
            (NODE_SPACING - NODE_HEIGHT).max(EDGE_COLLISION_MARGIN * 2.0)
        };
        let mut cursor = START_OFFSET;

        for component in components {
            let members: HashSet<_> = component.iter().map(String::as_str).collect();
            let rows: Vec<Vec<&str>> = layers
                .iter()
                .map(|layer| {
                    layer
                        .iter()
                        .map(String::as_str)
                        .filter(|id| members.contains(id))
                        .collect()
                })
                .collect();
            let anchor = rows
                .iter()
                .enumerate()
                .max_by_key(|(_, row)| row.len())
                .map(|(index, _)| index)
                .unwrap_or(0);
            let mut slots = HashMap::new();
            for row in &rows {
                let center = (row.len().saturating_sub(1)) as f32 / 2.0;
                for (index, &id) in row.iter().enumerate() {
                    slots.insert(id, index as f32 - center);
                }
            }

            for row in rows[..anchor].iter().rev() {
                for &id in row {
                    let children: Vec<_> = self
                        .edges
                        .iter()
                        .filter(|edge| edge.from == id && members.contains(edge.to.as_str()))
                        .map(|edge| edge.to.as_str())
                        .collect();
                    if children.len() > 1
                        || children.first().is_some_and(|child| incoming[*child] == 1)
                    {
                        slots.insert(id, slot_center(&children, &slots));
                    }
                }
            }
            for row in rows.iter().skip(anchor + 1) {
                for &id in row {
                    let parents: Vec<_> = self
                        .edges
                        .iter()
                        .filter(|edge| edge.to == id && members.contains(edge.from.as_str()))
                        .map(|edge| edge.from.as_str())
                        .collect();
                    if parents.len() > 1
                        || parents.first().is_some_and(|parent| outgoing[*parent] == 1)
                    {
                        slots.insert(id, slot_center(&parents, &slots));
                    }
                }
            }

            if rows
                .iter()
                .any(|row| row.windows(2).any(|pair| slots[pair[0]] >= slots[pair[1]]))
            {
                continue;
            }

            let scale = rows
                .iter()
                .flat_map(|row| row.windows(2))
                .map(|pair| {
                    let separated_groups = self
                        .node_membership
                        .get(pair[0])
                        .and_then(|path| path.first())
                        != self
                            .node_membership
                            .get(pair[1])
                            .and_then(|path| path.first());
                    let gap = if separated_groups {
                        SUBGRAPH_PADDING * 2.0 + EDGE_COLLISION_MARGIN
                    } else {
                        base_gap
                    };
                    (cross_size(pair[0]) / 2.0 + gap + cross_size(pair[1]) / 2.0)
                        / (slots[pair[1]] - slots[pair[0]])
                })
                .fold(NODE_SPACING, f32::max);
            let (min, max) =
                component
                    .iter()
                    .fold((f32::INFINITY, f32::NEG_INFINITY), |(min, max), id| {
                        let center = slots[id.as_str()] * scale;
                        let half = cross_size(id) / 2.0;
                        (min.min(center - half), max.max(center + half))
                    });
            let origin = cursor - min;
            for id in component {
                let position = positions.get_mut(id).expect("tree node has a position");
                let cross = origin + slots[id.as_str()] * scale;
                if top_down {
                    position.x = cross;
                } else {
                    position.y = cross;
                }
            }
            cursor += max - min + SUBGRAPH_PADDING * 2.0;
        }
    }

    fn separate_subgraphs(
        &self,
        positions: &mut HashMap<String, Point>,
        preserve_tree: bool,
        tree_subgraphs: &HashSet<String>,
    ) {
        let mut placed: Vec<(Rect, HashSet<String>)> = Vec::new();
        let top_down = matches!(self.direction, Direction::TopDown | Direction::BottomTop);
        for subgraph in &self.subgraphs {
            let members = subgraph_nodes(subgraph);
            let Some(bounds) = group_bounds(&members, positions, &self.nodes) else {
                continue;
            };
            let mut frame = padded_group_bounds(bounds);
            let mut shift = Point { x: 0.0, y: 0.0 };
            while let Some((previous, previous_members)) = placed
                .iter()
                .find(|(previous, _)| frame.intersects(previous))
            {
                let connects = |from: &HashSet<String>, to: &HashSet<String>| {
                    self.edges
                        .iter()
                        .any(|edge| from.contains(&edge.from) && to.contains(&edge.to))
                };
                let serial =
                    connects(previous_members, &members) != connects(&members, previous_members);
                let horizontal = top_down != serial;
                if horizontal {
                    let step = previous.max_x + SUBGRAPH_PADDING * 2.0 - frame.min_x;
                    frame.min_x += step;
                    frame.max_x += step;
                    shift.x += step;
                } else {
                    let step = previous.max_y + SUBGRAPH_PADDING * 2.0 - frame.min_y;
                    frame.min_y += step;
                    frame.max_y += step;
                    shift.y += step;
                }
            }
            for id in &members {
                if let Some(position) = positions.get_mut(id) {
                    position.x += shift.x;
                    position.y += shift.y;
                }
            }
            placed.push((frame, members));
        }

        for (frame, _) in &placed {
            for id in &self.order {
                if self
                    .node_membership
                    .get(id)
                    .is_some_and(|path| !path.is_empty())
                {
                    continue;
                }
                let point = positions[id];
                let node = &self.nodes[id];
                let bounds = node_rect(point, node.width, node.height);
                if !bounds.intersects(frame) {
                    continue;
                }
                let delta = if top_down {
                    if point.x < (frame.min_x + frame.max_x) / 2.0 {
                        frame.min_x - SUBGRAPH_PADDING - bounds.max_x
                    } else {
                        frame.max_x + SUBGRAPH_PADDING - bounds.min_x
                    }
                } else if point.y < (frame.min_y + frame.max_y) / 2.0 {
                    frame.min_y - SUBGRAPH_PADDING - bounds.max_y
                } else {
                    frame.max_y + SUBGRAPH_PADDING - bounds.min_y
                };
                let mut stack = vec![id.as_str()];
                let mut shifted = HashSet::new();
                while let Some(current) = stack.pop() {
                    if !shifted.insert(current) {
                        continue;
                    }
                    let position = positions.get_mut(current).unwrap();
                    if top_down {
                        position.x += delta;
                    } else {
                        position.y += delta;
                    }
                    stack.extend(
                        self.edges
                            .iter()
                            .filter(|edge| {
                                edge.from == current
                                    && self.node_membership.get(&edge.to).is_none_or(Vec::is_empty)
                            })
                            .map(|edge| edge.to.as_str()),
                    );
                }
            }
        }

        if preserve_tree {
            return;
        }

        let mut aligned = HashSet::new();
        for id in self.order.iter().rev() {
            if self
                .node_membership
                .get(id)
                .is_some_and(|path| !path.is_empty())
            {
                continue;
            }
            let children: Vec<_> = self
                .edges
                .iter()
                .filter(|edge| edge.from == **id)
                .map(|edge| edge.to.as_str())
                .collect();
            let mut child_groups = children
                .iter()
                .filter_map(|child| self.node_membership.get(*child)?.first());
            let spans_groups = child_groups
                .next()
                .is_some_and(|first| child_groups.any(|group| group != first));
            if !spans_groups && !children.iter().any(|child| aligned.contains(*child)) {
                continue;
            }
            let mut target = positions[id];
            let center = centroid(
                &children
                    .iter()
                    .filter_map(|child| positions.get(*child).copied())
                    .collect::<Vec<_>>(),
            );
            match self.direction {
                Direction::TopDown | Direction::BottomTop => target.x = center.x,
                Direction::LeftRight | Direction::RightLeft => target.y = center.y,
            }
            if self.position_clear(id, target, positions, false) {
                positions.insert(id.clone(), target);
                aligned.insert(id.as_str());
            }
        }

        for id in self.order.iter().rev() {
            if self
                .node_membership
                .get(id)
                .is_some_and(|path| path.iter().any(|group| tree_subgraphs.contains(group)))
            {
                continue;
            }
            let Some(group) = self.node_membership.get(id).and_then(|path| path.first()) else {
                continue;
            };
            let children: Vec<_> = self
                .edges
                .iter()
                .filter(|edge| {
                    edge.from == **id
                        && self
                            .node_membership
                            .get(&edge.to)
                            .and_then(|path| path.first())
                            == Some(group)
                })
                .filter_map(|edge| positions.get(&edge.to).copied())
                .collect();
            if children.len() < 2 {
                continue;
            }
            let mut target = positions[id];
            let center = centroid(&children);
            match self.direction {
                Direction::TopDown | Direction::BottomTop => target.x = center.x,
                Direction::LeftRight | Direction::RightLeft => target.y = center.y,
            }
            if self.position_clear(id, target, positions, true) {
                positions.insert(id.clone(), target);
            }
        }
    }

    fn position_clear(
        &self,
        id: &str,
        target: Point,
        positions: &HashMap<String, Point>,
        within_group: bool,
    ) -> bool {
        let node = &self.nodes[id];
        let bounds = node_rect(target, node.width, node.height);
        let group = |id: &str| self.node_membership.get(id).and_then(|path| path.first());
        positions
            .iter()
            .filter(|(other_id, _)| !within_group || group(other_id) == group(id))
            .all(|(other_id, position)| {
                other_id == id
                    || !self.nodes.get(other_id).is_some_and(|other| {
                        bounds.intersects(&node_rect(*position, other.width, other.height))
                    })
            })
    }

    fn compute_routes(
        &self,
        positions: &HashMap<String, Point>,
        overrides: Option<&LayoutOverrides>,
    ) -> Result<HashMap<String, Vec<Point>>> {
        let mut routes = HashMap::new();
        let mut label_bounds: HashMap<String, Rect> = HashMap::new();
        let mut edge_ids = Vec::with_capacity(self.edges.len());
        let mut pairings: HashMap<(String, String), Vec<(usize, bool)>> = HashMap::new();

        let mut node_bounds: HashMap<String, NodeBoundary> = HashMap::new();
        for (id, point) in positions {
            let node = self
                .nodes
                .get(id)
                .ok_or_else(|| anyhow!("node '{id}' missing definition"))?;
            node_bounds.insert(id.clone(), NodeBoundary::new(*point, node));
        }
        let group_frames: Vec<_> = self
            .subgraphs
            .iter()
            .filter_map(|subgraph| {
                let members = subgraph_nodes(subgraph);
                let bounds = group_bounds(&members, positions, &self.nodes)?;
                Some((members, padded_group_bounds(bounds)))
            })
            .collect();

        for (idx, edge) in self.edges.iter().enumerate() {
            let edge_id = edge_identifier(edge);
            edge_ids.push(edge_id);

            let mut a = edge.from.clone();
            let mut b = edge.to.clone();
            let mut is_forward = true;
            if a > b {
                std::mem::swap(&mut a, &mut b);
                is_forward = false;
            }

            pairings.entry((a, b)).or_default().push((idx, is_forward));
        }

        let mut auto_points: HashMap<usize, Vec<Point>> = HashMap::new();

        let has_override = |edge_idx: usize| -> bool {
            overrides.map_or(false, |ov| ov.edges.contains_key(&edge_ids[edge_idx]))
        };

        for ((a, b), entries) in pairings {
            if a == b || entries.len() < 2 {
                continue;
            }

            let mut forward = Vec::new();
            let mut backward = Vec::new();

            for (idx, is_forward) in entries {
                if is_forward {
                    forward.push(idx);
                } else {
                    backward.push(idx);
                }
            }

            if forward.is_empty() || backward.is_empty() {
                continue;
            }

            let from = *positions
                .get(&a)
                .ok_or_else(|| anyhow!("edge references unknown node '{}'", a))?;
            let to = *positions
                .get(&b)
                .ok_or_else(|| anyhow!("edge references unknown node '{}'", b))?;

            let dx = to.x - from.x;
            let dy = to.y - from.y;
            let distance = (dx * dx + dy * dy).sqrt();
            if distance <= f32::EPSILON {
                continue;
            }

            let max_offset = (distance * 0.5) - EDGE_COLLISION_MARGIN;
            if max_offset <= 0.0 {
                continue;
            }

            let base_offset = (distance * 0.25)
                .min(EDGE_BIDIRECTIONAL_OFFSET)
                .min(max_offset);
            if base_offset <= 0.0 {
                continue;
            }

            let max_stub = (distance * 0.5) - EDGE_COLLISION_MARGIN;
            if max_stub <= 0.0 {
                continue;
            }

            let stub_base = (distance * 0.25).min(EDGE_BIDIRECTIONAL_STUB).min(max_stub);
            if stub_base <= 0.0 {
                continue;
            }

            let mut first_pair_resolved = false;
            if let (Some(&f_idx0), Some(&b_idx0)) = (forward.first(), backward.first()) {
                if !has_override(f_idx0) && !has_override(b_idx0) {
                    if let Some((forward_points, backward_points)) = self
                        .resolve_bidirectional_pair(
                            from,
                            to,
                            &self.edges[f_idx0],
                            &self.edges[b_idx0],
                        )
                    {
                        auto_points.insert(f_idx0, forward_points.clone());
                        auto_points.insert(b_idx0, backward_points.clone());
                        first_pair_resolved = true;
                    }
                }
            }

            for (i, &edge_idx) in forward.iter().enumerate() {
                if first_pair_resolved && i == 0 {
                    continue;
                }
                if has_override(edge_idx) {
                    continue;
                }

                let factor = 1.0 + i as f32;
                let offset = (base_offset * factor).min(max_offset).max(base_offset);
                let stub = stub_base.min(max_stub);
                auto_points.insert(
                    edge_idx,
                    Self::generate_bidir_points(from, to, offset, stub, 1.0),
                );
            }

            for (i, &edge_idx) in backward.iter().enumerate() {
                if first_pair_resolved && i == 0 {
                    continue;
                }
                if has_override(edge_idx) {
                    continue;
                }

                let factor = 1.0 + i as f32;
                let offset = (base_offset * factor).min(max_offset).max(base_offset);
                let stub = stub_base.min(max_stub);
                let mut points = Self::generate_bidir_points(from, to, offset, stub, -1.0);
                points.reverse();
                auto_points.insert(edge_idx, points);
            }
        }

        for (edge_idx, edge) in self.edges.iter().enumerate() {
            let edge_id = &edge_ids[edge_idx];
            let from = *positions
                .get(&edge.from)
                .ok_or_else(|| anyhow!("edge references unknown node '{}'", edge.from))?;
            let to = *positions
                .get(&edge.to)
                .ok_or_else(|| anyhow!("edge references unknown node '{}'", edge.to))?;

            let mut middle_points: Vec<Point> = Vec::new();
            let has_custom_override =
                if let Some(custom) = overrides.and_then(|ov| ov.edges.get(edge_id)) {
                    middle_points.extend(custom.points.iter().copied());
                    true
                } else {
                    if let Some(points) = auto_points.get(&edge_idx) {
                        middle_points.extend(points.iter().copied());
                    }
                    false
                };

            if !has_custom_override && middle_points.is_empty() {
                let backward = match self.direction {
                    Direction::TopDown => to.y < from.y,
                    Direction::BottomTop => to.y > from.y,
                    Direction::LeftRight => to.x < from.x,
                    Direction::RightLeft => to.x > from.x,
                };
                let groups = self
                    .node_membership
                    .get(&edge.from)
                    .and_then(|path| path.first())
                    .zip(
                        self.node_membership
                            .get(&edge.to)
                            .and_then(|path| path.first()),
                    );
                if backward && groups.is_some_and(|(from, to)| from != to) {
                    if let Some(bounds) = group_frames
                        .iter()
                        .filter(|(members, _)| {
                            members.contains(&edge.from) || members.contains(&edge.to)
                        })
                        .map(|(_, frame)| *frame)
                        .reduce(|a, b| Rect {
                            min_x: a.min_x.min(b.min_x),
                            max_x: a.max_x.max(b.max_x),
                            min_y: a.min_y.min(b.min_y),
                            max_y: a.max_y.max(b.max_y),
                        })
                    {
                        let candidates = match self.direction {
                            Direction::TopDown | Direction::BottomTop => [
                                side_points(from, to, bounds.min_x - EDGE_COLLISION_MARGIN),
                                side_points(from, to, bounds.max_x + EDGE_COLLISION_MARGIN),
                            ],
                            Direction::LeftRight | Direction::RightLeft => [
                                row_points(from, to, bounds.min_y - EDGE_COLLISION_MARGIN),
                                row_points(from, to, bounds.max_y + EDGE_COLLISION_MARGIN),
                            ],
                        };
                        middle_points.extend(
                            candidates
                                .into_iter()
                                .min_by(|a, b| {
                                    let a = build_route(from, a, to);
                                    let b = build_route(from, b, to);
                                    self.route_collides_with_nodes(edge, &a, &node_bounds)
                                        .cmp(&self.route_collides_with_nodes(
                                            edge,
                                            &b,
                                            &node_bounds,
                                        ))
                                        .then_with(|| {
                                            count_route_intersections(&a, &routes)
                                                .cmp(&count_route_intersections(&b, &routes))
                                        })
                                        .then_with(|| route_length(&a).total_cmp(&route_length(&b)))
                                })
                                .unwrap(),
                        );
                    }
                } else if let Some(label) = &edge.label
                    && matches!(self.direction, Direction::TopDown | Direction::BottomTop)
                {
                    if backward {
                        let label_width = measure_label_box(&normalize_label_lines(label)).0;
                        let x = node_bounds[&edge.from]
                            .rect
                            .min_x
                            .min(node_bounds[&edge.to].rect.min_x)
                            - EDGE_COLLISION_MARGIN
                            - label_width / 2.0;
                        middle_points.extend(side_points(from, to, x));
                    } else {
                        middle_points.push(Point {
                            x: to.x,
                            y: from.y + (to.y - from.y) * 0.65,
                        });
                    }
                }
            }

            let mut path = build_route(from, &middle_points, to);
            if !has_custom_override {
                let unrelated: Vec<_> = group_frames
                    .iter()
                    .filter(|(members, _)| {
                        !members.contains(&edge.from) && !members.contains(&edge.to)
                    })
                    .map(|(_, frame)| *frame)
                    .collect();
                let blockers: Vec<_> = unrelated
                    .iter()
                    .copied()
                    .filter(|frame| route_intersects_rect(&path, *frame))
                    .collect();
                if !blockers.is_empty() {
                    let bounds = blockers.iter().fold(blockers[0], |bounds, frame| Rect {
                        min_x: bounds.min_x.min(frame.min_x),
                        max_x: bounds.max_x.max(frame.max_x),
                        min_y: bounds.min_y.min(frame.min_y),
                        max_y: bounds.max_y.max(frame.max_y),
                    });
                    path = [
                        build_route(
                            from,
                            &side_points(from, to, bounds.min_x - EDGE_COLLISION_MARGIN),
                            to,
                        ),
                        build_route(
                            from,
                            &side_points(from, to, bounds.max_x + EDGE_COLLISION_MARGIN),
                            to,
                        ),
                        build_route(
                            from,
                            &row_points(from, to, bounds.min_y - EDGE_COLLISION_MARGIN),
                            to,
                        ),
                        build_route(
                            from,
                            &row_points(from, to, bounds.max_y + EDGE_COLLISION_MARGIN),
                            to,
                        ),
                    ]
                    .into_iter()
                    .filter(|candidate| {
                        !unrelated
                            .iter()
                            .any(|frame| route_intersects_rect(candidate, *frame))
                    })
                    .min_by(|a, b| route_length(a).total_cmp(&route_length(b)))
                    .unwrap_or(path);
                }
            }

            let mut base_label_collision =
                self.label_collides_with_nodes(edge, &path, &node_bounds);
            let base_node_collision = self.route_collides_with_nodes(edge, &path, &node_bounds);
            if route_intersects_label_rects(&path, &label_bounds) {
                base_label_collision = true;
            }
            if let Some(rect) = label_rect_for_route(edge, &path) {
                let inflated = rect.inflate(EDGE_COLLISION_MARGIN);
                if label_overlaps_existing(edge_id, inflated, &label_bounds) {
                    base_label_collision = true;
                }
            }
            let base_intersections = count_route_intersections(&path, &routes);

            if middle_points.is_empty()
                && !has_override(edge_idx)
                && (base_label_collision || base_node_collision || base_intersections > 0)
            {
                if let Some(adjusted) = self.adjust_edge_for_conflicts(
                    from,
                    to,
                    edge,
                    &node_bounds,
                    &routes,
                    &label_bounds,
                    edge_id,
                    base_label_collision,
                    base_node_collision,
                    base_intersections,
                ) {
                    path = build_route(from, &adjusted, to);
                }
            }

            if !has_custom_override {
                let mut detour_attempts = 0_usize;
                loop {
                    let mut requires_detour =
                        self.route_collides_with_nodes(edge, &path, &node_bounds)
                            || self.label_collides_with_nodes(edge, &path, &node_bounds)
                            || route_intersects_label_rects(&path, &label_bounds);

                    if !requires_detour {
                        if let Some(rect) = label_rect_for_route(edge, &path) {
                            let inflated = rect.inflate(EDGE_COLLISION_MARGIN);
                            if label_overlaps_existing(edge_id, inflated, &label_bounds) {
                                requires_detour = true;
                            }
                        }
                    }

                    if !requires_detour {
                        break;
                    }

                    if let Some(candidate) = self.detour_route_for_collisions(
                        edge,
                        &path,
                        &node_bounds,
                        &routes,
                        &label_bounds,
                        edge_id,
                    ) {
                        path = candidate;
                        detour_attempts += 1;
                        if detour_attempts >= 3 {
                            break;
                        }
                    } else {
                        break;
                    }
                }
            }

            if has_custom_override {
                if let Some(custom) = overrides.and_then(|ov| ov.edges.get(edge_id)) {
                    path = build_route(from, &custom.points, to);
                }
            }

            if let (Some(from_bounds), Some(to_bounds)) =
                (node_bounds.get(&edge.from), node_bounds.get(&edge.to))
            {
                trim_route_endpoints(&mut path, from_bounds, to_bounds);
            }

            if let Some(label_rect) = label_rect_for_route(edge, &path) {
                label_bounds.insert(edge_id.clone(), label_rect.inflate(EDGE_COLLISION_MARGIN));
            }

            routes.insert(edge_id.clone(), path);
        }

        Ok(routes)
    }

    fn resolve_bidirectional_pair(
        &self,
        from: Point,
        to: Point,
        forward_edge: &Edge,
        backward_edge: &Edge,
    ) -> Option<(Vec<Point>, Vec<Point>)> {
        let dx = to.x - from.x;
        let dy = to.y - from.y;
        let distance = (dx * dx + dy * dy).sqrt();
        if distance <= f32::EPSILON {
            return None;
        }

        let max_offset = (distance * 0.5) - EDGE_COLLISION_MARGIN;
        if max_offset <= 0.0 {
            return None;
        }

        let max_stub = (distance * 0.5) - EDGE_COLLISION_MARGIN;
        if max_stub <= 0.0 {
            return None;
        }

        let base_offset = (distance * 0.25)
            .min(EDGE_BIDIRECTIONAL_OFFSET)
            .min(max_offset);
        let base_stub = (distance * 0.25).min(EDGE_BIDIRECTIONAL_STUB).min(max_stub);

        if base_offset <= 0.0 || base_stub <= 0.0 {
            return None;
        }

        let (from_node, to_node) = match (
            self.nodes.get(&forward_edge.from),
            self.nodes.get(&forward_edge.to),
        ) {
            (Some(a), Some(b)) => (a, b),
            _ => return None,
        };

        let from_rect =
            node_rect(from, from_node.width, from_node.height).inflate(EDGE_COLLISION_MARGIN);
        let to_rect = node_rect(to, to_node.width, to_node.height).inflate(EDGE_COLLISION_MARGIN);

        let mut fallback: Option<(Vec<Point>, Vec<Point>)> = None;

        for attempt in 0..=EDGE_COLLISION_MAX_ITER {
            let offset = (base_offset + attempt as f32 * EDGE_BIDIRECTIONAL_OFFSET_STEP)
                .min(max_offset)
                .max(base_offset);
            let stub = (base_stub + attempt as f32 * EDGE_BIDIRECTIONAL_STUB_STEP)
                .min(max_stub)
                .max(base_stub);

            let forward_points = Diagram::generate_bidir_points(from, to, offset, stub, 1.0);
            let mut backward_points = Diagram::generate_bidir_points(from, to, offset, stub, -1.0);
            backward_points.reverse();

            let forward_route = build_route(from, &forward_points, to);
            let backward_route = build_route(to, &backward_points, from);

            let forward_label = label_rect_for_route(forward_edge, &forward_route)
                .map(|rect| rect.inflate(EDGE_COLLISION_MARGIN));
            let backward_label = label_rect_for_route(backward_edge, &backward_route)
                .map(|rect| rect.inflate(EDGE_COLLISION_MARGIN));

            let mut collision = false;

            if let Some(rect) = forward_label {
                if rect.intersects(&from_rect) || rect.intersects(&to_rect) {
                    collision = true;
                }
            }

            if let Some(rect) = backward_label {
                if rect.intersects(&from_rect) || rect.intersects(&to_rect) {
                    collision = true;
                }
            }

            if let (Some(a), Some(b)) = (forward_label, backward_label) {
                if a.intersects(&b) {
                    collision = true;
                }
            }

            if !collision {
                return Some((forward_points, backward_points));
            }

            fallback = Some((forward_points, backward_points));

            if (offset - max_offset).abs() < f32::EPSILON && (stub - max_stub).abs() < f32::EPSILON
            {
                break;
            }
        }

        fallback
    }

    fn adjust_edge_for_conflicts(
        &self,
        from: Point,
        to: Point,
        edge: &Edge,
        node_bounds: &HashMap<String, NodeBoundary>,
        existing_routes: &HashMap<String, Vec<Point>>,
        existing_label_bounds: &HashMap<String, Rect>,
        edge_id: &str,
        base_label_collision: bool,
        base_node_collision: bool,
        base_intersections: usize,
    ) -> Option<Vec<Point>> {
        let base_metric = (
            base_node_collision as u8,
            base_label_collision as u8,
            base_intersections,
        );
        if base_metric == (0_u8, 0_u8, 0_usize) {
            return None;
        }

        let (from_bounds, to_bounds) =
            match (node_bounds.get(&edge.from), node_bounds.get(&edge.to)) {
                (Some(a), Some(b)) => (a, b),
                _ => return None,
            };

        let dx = to.x - from.x;
        let dy = to.y - from.y;
        let distance = (dx * dx + dy * dy).sqrt();
        if distance <= f32::EPSILON {
            return None;
        }

        let max_offset = (distance * 0.5) - EDGE_COLLISION_MARGIN;
        let max_stub = (distance * 0.5) - EDGE_COLLISION_MARGIN;
        if max_offset <= 0.0 || max_stub <= 0.0 {
            return None;
        }

        let mut base_offset = (distance * 0.25).min(max_offset);
        let mut base_stub = (distance * 0.25).min(max_stub);

        if !base_node_collision {
            base_offset = base_offset.min(EDGE_SINGLE_OFFSET);
            base_stub = base_stub.min(EDGE_SINGLE_STUB);
        }

        if base_offset <= 0.0 || base_stub <= 0.0 {
            return None;
        }

        let mut best_metric = base_metric;
        let mut best_points: Option<Vec<Point>> = None;
        let mut found_perfect = false;

        'search: for &normal_sign in &[1.0, -1.0] {
            for attempt in 0..=EDGE_COLLISION_MAX_ITER {
                let offset = (base_offset + attempt as f32 * EDGE_SINGLE_OFFSET_STEP)
                    .min(max_offset)
                    .max(base_offset);
                let stub = (base_stub + attempt as f32 * EDGE_SINGLE_STUB_STEP)
                    .min(max_stub)
                    .max(base_stub);

                let points = Diagram::generate_bidir_points(from, to, offset, stub, normal_sign);
                if evaluate_candidate_route(
                    self,
                    edge,
                    edge_id,
                    from,
                    to,
                    node_bounds,
                    existing_routes,
                    existing_label_bounds,
                    points,
                    &mut best_metric,
                    &mut best_points,
                ) {
                    found_perfect = true;
                    break 'search;
                }

                if (offset - max_offset).abs() < f32::EPSILON
                    && (stub - max_stub).abs() < f32::EPSILON
                {
                    break;
                }
            }
        }

        if found_perfect {
            return best_points;
        }

        for candidate in generate_orthogonal_routes(from, to, self.direction) {
            if evaluate_candidate_route(
                self,
                edge,
                edge_id,
                from,
                to,
                node_bounds,
                existing_routes,
                existing_label_bounds,
                candidate,
                &mut best_metric,
                &mut best_points,
            ) {
                found_perfect = true;
                break;
            }
        }

        if !found_perfect {
            for candidate in generate_axis_detours(from, to, from_bounds, to_bounds) {
                if evaluate_candidate_route(
                    self,
                    edge,
                    edge_id,
                    from,
                    to,
                    node_bounds,
                    existing_routes,
                    existing_label_bounds,
                    candidate,
                    &mut best_metric,
                    &mut best_points,
                ) {
                    found_perfect = true;
                    break;
                }
            }
        }

        if found_perfect {
            return best_points;
        }

        if best_metric < base_metric {
            best_points
        } else {
            None
        }
    }

    fn detour_route_for_collisions(
        &self,
        edge: &Edge,
        route: &[Point],
        node_bounds: &HashMap<String, NodeBoundary>,
        existing_routes: &HashMap<String, Vec<Point>>,
        existing_label_bounds: &HashMap<String, Rect>,
        edge_id: &str,
    ) -> Option<Vec<Point>> {
        if route.len() < 2 {
            return None;
        }

        let best_node_collision = self.route_collides_with_nodes(edge, route, node_bounds) as u8;
        let mut best_label_collision =
            self.label_collides_with_nodes(edge, route, node_bounds) as u8;
        if route_intersects_label_rects(route, existing_label_bounds) {
            best_label_collision = 1;
        }
        if let Some(rect) = label_rect_for_route(edge, route) {
            if label_overlaps_existing(
                edge_id,
                rect.inflate(EDGE_COLLISION_MARGIN),
                existing_label_bounds,
            ) {
                best_label_collision = 1;
            }
        }
        let mut best_metric = (
            best_node_collision,
            best_label_collision,
            count_route_intersections(route, existing_routes),
        );

        if best_metric.0 == 0 {
            return None;
        }

        let clearance = EDGE_COLLISION_MARGIN * 2.0 + 8.0;
        let mut best_route: Option<Vec<Point>> = None;

        for segment_idx in 0..route.len() - 1 {
            let a = route[segment_idx];
            let b = route[segment_idx + 1];

            let mut nodes: Vec<_> = node_bounds.iter().collect();
            nodes.sort_by(|(a, _), (b, _)| a.cmp(b));
            for (node_id, bounds) in nodes {
                if node_id == &edge.from || node_id == &edge.to {
                    continue;
                }

                let inflated = bounds.rect.inflate(EDGE_COLLISION_MARGIN);
                if !inflated.intersects_segment(a, b) {
                    continue;
                }

                let detour_candidates = [
                    vec![
                        Point {
                            x: a.x,
                            y: inflated.min_y - clearance,
                        },
                        Point {
                            x: b.x,
                            y: inflated.min_y - clearance,
                        },
                    ],
                    vec![
                        Point {
                            x: a.x,
                            y: inflated.max_y + clearance,
                        },
                        Point {
                            x: b.x,
                            y: inflated.max_y + clearance,
                        },
                    ],
                    vec![
                        Point {
                            x: inflated.min_x - clearance,
                            y: a.y,
                        },
                        Point {
                            x: inflated.min_x - clearance,
                            y: b.y,
                        },
                    ],
                    vec![
                        Point {
                            x: inflated.max_x + clearance,
                            y: a.y,
                        },
                        Point {
                            x: inflated.max_x + clearance,
                            y: b.y,
                        },
                    ],
                ];

                for detour in detour_candidates {
                    let mut candidate = Vec::new();
                    candidate.extend_from_slice(&route[..=segment_idx]);
                    candidate.extend(detour.iter());
                    candidate.extend_from_slice(&route[segment_idx + 1..]);
                    simplify_route(&mut candidate);

                    let candidate_node_collision =
                        self.route_collides_with_nodes(edge, &candidate, node_bounds) as u8;
                    let mut candidate_label_collision =
                        self.label_collides_with_nodes(edge, &candidate, node_bounds) as u8;
                    if route_intersects_label_rects(&candidate, existing_label_bounds) {
                        candidate_label_collision = 1;
                    }
                    if let Some(rect) = label_rect_for_route(edge, &candidate) {
                        if label_overlaps_existing(
                            edge_id,
                            rect.inflate(EDGE_COLLISION_MARGIN),
                            existing_label_bounds,
                        ) {
                            candidate_label_collision = 1;
                        }
                    }
                    let candidate_metric = (
                        candidate_node_collision,
                        candidate_label_collision,
                        count_route_intersections(&candidate, existing_routes),
                    );

                    if candidate_metric < best_metric {
                        best_metric = candidate_metric;
                        best_route = Some(candidate);
                        if best_metric == (0, 0, 0) {
                            return best_route;
                        }
                    }
                }
            }
        }

        best_route
    }

    fn label_collides_with_nodes(
        &self,
        edge: &Edge,
        route: &[Point],
        node_bounds: &HashMap<String, NodeBoundary>,
    ) -> bool {
        let rect = match label_rect_for_route(edge, route) {
            Some(rect) => rect.inflate(EDGE_COLLISION_MARGIN),
            None => return false,
        };

        node_bounds
            .values()
            .any(|bounds| rect.intersects(&bounds.rect))
    }

    fn route_collides_with_nodes(
        &self,
        edge: &Edge,
        route: &[Point],
        node_bounds: &HashMap<String, NodeBoundary>,
    ) -> bool {
        if route.len() < 2 {
            return false;
        }

        for segment in route.windows(2) {
            let a = segment[0];
            let b = segment[1];
            for (node_id, bounds) in node_bounds {
                if node_id == &edge.from || node_id == &edge.to {
                    continue;
                }
                if bounds
                    .rect
                    .inflate(EDGE_COLLISION_MARGIN)
                    .intersects_segment(a, b)
                {
                    return true;
                }
            }
        }

        false
    }

    fn generate_bidir_points(
        from: Point,
        to: Point,
        offset: f32,
        stub: f32,
        normal_sign: f32,
    ) -> Vec<Point> {
        let dx = to.x - from.x;
        let dy = to.y - from.y;
        let distance = (dx * dx + dy * dy).sqrt();
        if distance <= f32::EPSILON {
            return Vec::new();
        }

        let tangent_x = dx / distance;
        let tangent_y = dy / distance;
        let normal_x = -tangent_y;
        let normal_y = tangent_x;

        let offset_vec_x = normal_x * offset * normal_sign;
        let offset_vec_y = normal_y * offset * normal_sign;

        let stub_clamped = stub.min(distance / 2.0 - 1.0).max(0.0);
        if stub_clamped <= 0.0 {
            return vec![Point {
                x: (from.x + to.x) * 0.5 + offset_vec_x,
                y: (from.y + to.y) * 0.5 + offset_vec_y,
            }];
        }

        let stub_vec_x = tangent_x * stub_clamped;
        let stub_vec_y = tangent_y * stub_clamped;

        let first = Point {
            x: from.x + stub_vec_x + offset_vec_x,
            y: from.y + stub_vec_y + offset_vec_y,
        };

        let middle = Point {
            x: (from.x + to.x) * 0.5 + offset_vec_x,
            y: (from.y + to.y) * 0.5 + offset_vec_y,
        };

        let second = Point {
            x: to.x - stub_vec_x + offset_vec_x,
            y: to.y - stub_vec_y + offset_vec_y,
        };

        vec![first, middle, second]
    }

    pub fn remove_node(&mut self, node_id: &str) -> bool {
        let existed = self.nodes.remove(node_id).is_some();
        if existed {
            self.order.retain(|id| id != node_id);
            self.edges
                .retain(|edge| edge.from != node_id && edge.to != node_id);
            self.node_membership.remove(node_id);
            prune_node_from_subgraphs(&mut self.subgraphs, node_id);
        }
        existed
    }

    pub fn remove_edge_by_identifier(&mut self, edge_id: &str) -> bool {
        let Some(index) = self
            .edges
            .iter()
            .position(|edge| edge_identifier(edge) == edge_id)
        else {
            return false;
        };
        self.edges.remove(index);
        true
    }

    pub fn to_definition(&self) -> String {
        if let DiagramKind::Gantt(gantt) = &self.kind {
            let mut source = gantt.original_source.clone();
            if !source.ends_with('\n') {
                source.push('\n');
            }
            return source;
        }

        let mut lines = Vec::new();
        lines.push(format!("graph {}", self.direction.as_token()));

        let mut emitted = HashSet::new();

        for (idx, subgraph) in self.subgraphs.iter().enumerate() {
            self.emit_subgraph_definition(subgraph, 1, &mut lines, &mut emitted);
            if idx + 1 != self.subgraphs.len() {
                lines.push(String::new());
            }
        }

        if !self.subgraphs.is_empty() && self.order.iter().any(|id| !emitted.contains(id)) {
            lines.push(String::new());
        }

        for id in &self.order {
            if emitted.contains(id) {
                continue;
            }
            if let Some(node) = self.nodes.get(id) {
                if let Some(image) = &node.image {
                    lines.push(Self::format_image_comment(id, image));
                }
                lines.push(Self::format_node_line(id, node));
            }
        }

        if !self.edges.is_empty() && !lines.is_empty() {
            lines.push(String::new());
        }

        for edge in &self.edges {
            lines.push(Self::format_edge_line(edge));
        }

        while matches!(lines.last(), Some(line) if line.is_empty()) {
            lines.pop();
        }

        let mut output = lines.join("\n");
        output.push('\n');
        output
    }

    fn emit_subgraph_definition(
        &self,
        subgraph: &Subgraph,
        depth: usize,
        lines: &mut Vec<String>,
        emitted: &mut HashSet<String>,
    ) {
        let indent = "    ".repeat(depth);
        let header = if subgraph.label == subgraph.id {
            subgraph.id.clone()
        } else {
            format!("{}[{}]", subgraph.id, subgraph.label)
        };
        lines.push(format!("{}subgraph {}", indent, header));

        let inner_indent = "    ".repeat(depth + 1);
        let direct_nodes: HashSet<&str> = subgraph.nodes.iter().map(|id| id.as_str()).collect();
        for id in &self.order {
            if !direct_nodes.contains(id.as_str()) {
                continue;
            }
            if emitted.insert(id.clone()) {
                if let Some(node) = self.nodes.get(id) {
                    if let Some(image) = &node.image {
                        lines.push(format!(
                            "{}{}",
                            inner_indent,
                            Self::format_image_comment(id, image)
                        ));
                    }
                    lines.push(format!(
                        "{}{}",
                        inner_indent,
                        Self::format_node_line(id, node)
                    ));
                }
            }
        }

        for child in &subgraph.children {
            self.emit_subgraph_definition(child, depth + 1, lines, emitted);
        }

        lines.push(format!("{}end", indent));
    }

    fn format_node_line(id: &str, node: &Node) -> String {
        node.shape.format_spec(id, &node.label)
    }

    fn format_image_comment(id: &str, image: &NodeImage) -> String {
        let encoded = BASE64_STANDARD.encode(&image.data);
        let sanitized_padding = if image.padding.is_finite() && image.padding >= 0.0 {
            image.padding
        } else {
            0.0
        };
        let padding_str = Self::format_padding_value(sanitized_padding);
        format!(
            "{} {} {} padding={} {}",
            IMAGE_COMMENT_PREFIX, id, image.mime_type, padding_str, encoded
        )
    }

    fn format_padding_value(value: f32) -> String {
        let mut formatted = format!("{value:.3}");
        if let Some(dot_index) = formatted.find('.') {
            while formatted.len() > dot_index && formatted.ends_with('0') {
                formatted.pop();
            }
            if formatted.ends_with('.') {
                formatted.pop();
            }
        }
        if formatted.is_empty() {
            "0".to_string()
        } else {
            formatted
        }
    }

    fn format_edge_line(edge: &Edge) -> String {
        if let Some(label) = &edge.label {
            format!(
                "{} {}|{}| {}",
                edge.from,
                edge.kind.connector(edge.arrow),
                if label.contains(['|', ';']) {
                    format!("\"{label}\"")
                } else {
                    label.clone()
                },
                edge.to
            )
        } else {
            format!(
                "{} {} {}",
                edge.from,
                edge.kind.connector(edge.arrow),
                edge.to
            )
        }
    }
}

fn route_intersects_label_rects(route: &[Point], label_bounds: &HashMap<String, Rect>) -> bool {
    label_bounds
        .values()
        .any(|rect| route_intersects_rect(route, *rect))
}

fn route_intersects_rect(route: &[Point], rect: Rect) -> bool {
    route
        .windows(2)
        .any(|segment| rect.intersects_segment(segment[0], segment[1]))
}

fn label_overlaps_existing(
    current_id: &str,
    rect: Rect,
    label_bounds: &HashMap<String, Rect>,
) -> bool {
    for (edge_id, other_rect) in label_bounds {
        if edge_id == current_id {
            continue;
        }
        if rect.intersects(other_rect) {
            return true;
        }
    }

    false
}

fn evaluate_candidate_route(
    diagram: &Diagram,
    edge: &Edge,
    edge_id: &str,
    from: Point,
    to: Point,
    node_bounds: &HashMap<String, NodeBoundary>,
    existing_routes: &HashMap<String, Vec<Point>>,
    existing_label_bounds: &HashMap<String, Rect>,
    points: Vec<Point>,
    best_metric: &mut (u8, u8, usize),
    best_points: &mut Option<Vec<Point>>,
) -> bool {
    let route = build_route(from, &points, to);
    let node_collision = diagram.route_collides_with_nodes(edge, &route, node_bounds);
    let mut label_collision = diagram.label_collides_with_nodes(edge, &route, node_bounds);
    if route_intersects_label_rects(&route, existing_label_bounds) {
        label_collision = true;
    }
    if let Some(rect) = label_rect_for_route(edge, &route) {
        let inflated = rect.inflate(EDGE_COLLISION_MARGIN);
        if label_overlaps_existing(edge_id, inflated, existing_label_bounds) {
            label_collision = true;
        }
    }
    let intersections = count_route_intersections(&route, existing_routes);
    let candidate_metric = (node_collision as u8, label_collision as u8, intersections);

    if candidate_metric < *best_metric {
        *best_metric = candidate_metric;
        *best_points = Some(points);
    }

    *best_metric == (0_u8, 0_u8, 0_usize)
}

fn generate_axis_detours(
    from: Point,
    to: Point,
    from_bounds: &NodeBoundary,
    to_bounds: &NodeBoundary,
) -> Vec<Vec<Point>> {
    let mut candidates = Vec::new();

    let horizontal_span = (from.x - to.x).abs();
    let vertical_span = (from.y - to.y).abs();

    let max_height = from_bounds.height.max(to_bounds.height);
    let max_width = from_bounds.width.max(to_bounds.width);
    let vertical_clearance = max_height + EDGE_COLLISION_MARGIN * 4.0;
    let horizontal_clearance = max_width + EDGE_COLLISION_MARGIN * 4.0;

    if horizontal_span > max_width * 0.5 {
        let above = from.y.min(to.y) - vertical_clearance;
        candidates.push(vec![
            Point {
                x: from.x,
                y: above,
            },
            Point { x: to.x, y: above },
        ]);

        let below = from.y.max(to.y) + vertical_clearance;
        candidates.push(vec![
            Point {
                x: from.x,
                y: below,
            },
            Point { x: to.x, y: below },
        ]);
    }

    if vertical_span > max_height * 0.5 {
        let left = from.x.min(to.x) - horizontal_clearance;
        candidates.push(vec![
            Point { x: left, y: from.y },
            Point { x: left, y: to.y },
        ]);

        let right = from.x.max(to.x) + horizontal_clearance;
        candidates.push(vec![
            Point {
                x: right,
                y: from.y,
            },
            Point { x: right, y: to.y },
        ]);
    }

    candidates
}

fn generate_orthogonal_routes(from: Point, to: Point, direction: Direction) -> Vec<Vec<Point>> {
    let dx = to.x - from.x;
    let dy = to.y - from.y;

    if dx.abs() < 1e-3_f32 || dy.abs() < 1e-3_f32 {
        return Vec::new();
    }

    let vertical_stub = compute_orthogonal_stub(dy);
    let horizontal_stub = compute_orthogonal_stub(dx);

    let mut routes = Vec::new();

    let vertical_first =
        build_orthogonal_route(from, to, dx, dy, vertical_stub, horizontal_stub, true);
    let horizontal_first =
        build_orthogonal_route(from, to, dx, dy, vertical_stub, horizontal_stub, false);

    match direction {
        Direction::TopDown | Direction::BottomTop => {
            routes.push(vertical_first);
            routes.push(horizontal_first);
        }
        Direction::LeftRight | Direction::RightLeft => {
            routes.push(horizontal_first);
            routes.push(vertical_first);
        }
    }

    routes
}

fn compute_orthogonal_stub(delta: f32) -> f32 {
    let span = delta.abs();
    if span >= EDGE_ORTHO_MIN_STUB * 2.0 {
        EDGE_ORTHO_MIN_STUB
    } else {
        span * 0.5
    }
}

fn build_orthogonal_route(
    from: Point,
    to: Point,
    dx: f32,
    dy: f32,
    vertical_stub: f32,
    horizontal_stub: f32,
    vertical_first: bool,
) -> Vec<Point> {
    let mut points = Vec::new();

    if vertical_first {
        let v_sign = if dy >= 0.0 { 1.0 } else { -1.0 };
        let h_sign = if dx >= 0.0 { 1.0 } else { -1.0 };

        if vertical_stub > 1e-2_f32 {
            points.push(Point {
                x: from.x,
                y: from.y + v_sign * vertical_stub,
            });
        }

        points.push(Point { x: from.x, y: to.y });

        if horizontal_stub > 1e-2_f32 {
            points.push(Point {
                x: to.x - h_sign * horizontal_stub,
                y: to.y,
            });
        }
    } else {
        let h_sign = if dx >= 0.0 { 1.0 } else { -1.0 };
        let v_sign = if dy >= 0.0 { 1.0 } else { -1.0 };

        if horizontal_stub > 1e-2_f32 {
            points.push(Point {
                x: from.x + h_sign * horizontal_stub,
                y: from.y,
            });
        }

        points.push(Point { x: to.x, y: from.y });

        if vertical_stub > 1e-2_f32 {
            points.push(Point {
                x: to.x,
                y: to.y - v_sign * vertical_stub,
            });
        }
    }

    points
}

fn format_points(points: &[(f32, f32)]) -> String {
    points
        .iter()
        .map(|(x, y)| format!("{:.1},{:.1}", x, y))
        .collect::<Vec<_>>()
        .join(" ")
}

fn svg_safe_id(prefix: &str, id: &str) -> String {
    let mut sanitized = String::with_capacity(prefix.len() + id.len());
    sanitized.push_str(prefix);
    for ch in id.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | ':') {
            sanitized.push(ch);
        } else {
            sanitized.push('_');
        }
    }
    sanitized
}

impl NodeShape {
    pub fn as_str(&self) -> &'static str {
        match self {
            NodeShape::Rectangle => "rectangle",
            NodeShape::Stadium => "stadium",
            NodeShape::Circle => "circle",
            NodeShape::DoubleCircle => "double-circle",
            NodeShape::Diamond => "diamond",
            NodeShape::Subroutine => "subroutine",
            NodeShape::Cylinder => "cylinder",
            NodeShape::Hexagon => "hexagon",
            NodeShape::Parallelogram => "parallelogram",
            NodeShape::ParallelogramAlt => "parallelogram-alt",
            NodeShape::Trapezoid => "trapezoid",
            NodeShape::TrapezoidAlt => "trapezoid-alt",
            NodeShape::Asymmetric => "asymmetric",
        }
    }

    fn default_fill_color(&self) -> &'static str {
        match self {
            NodeShape::Rectangle => "#fde68a",
            NodeShape::Stadium => "#c4f1f9",
            NodeShape::Circle => "#e9d8fd",
            NodeShape::DoubleCircle => "#bfdbfe",
            NodeShape::Diamond => "#fbcfe8",
            NodeShape::Subroutine => "#fed7aa",
            NodeShape::Cylinder => "#bbf7d0",
            NodeShape::Hexagon => "#fca5a5",
            NodeShape::Parallelogram => "#c7d2fe",
            NodeShape::ParallelogramAlt => "#a5f3fc",
            NodeShape::Trapezoid => "#fce7f3",
            NodeShape::TrapezoidAlt => "#fcd5ce",
            NodeShape::Asymmetric => "#f5d0fe",
        }
    }

    fn format_spec(&self, id: &str, label: &str) -> String {
        match self {
            NodeShape::Rectangle => {
                if label == id {
                    id.to_string()
                } else {
                    format!("{id}[{label}]")
                }
            }
            NodeShape::Stadium => format!("{id}({label})"),
            NodeShape::Circle => format!("{id}(({label}))"),
            NodeShape::DoubleCircle => format!("{id}((({label})))"),
            NodeShape::Diamond => format!("{id}{{{label}}}"),
            NodeShape::Subroutine => format!("{id}[[{label}]]"),
            NodeShape::Cylinder => format!("{id}[({label})]"),
            NodeShape::Hexagon => format!("{id}{{{{{label}}}}}"),
            NodeShape::Parallelogram => format!("{id}[/{label}/]"),
            NodeShape::ParallelogramAlt => format!("{id}[\\{label}\\]"),
            NodeShape::Trapezoid => format!("{id}[/{label}\\]"),
            NodeShape::TrapezoidAlt => format!("{id}[\\{label}/]"),
            NodeShape::Asymmetric => format!("{id}>{label}]"),
        }
    }

    fn render_svg_shape(
        &self,
        svg: &mut String,
        position: Point,
        width: f32,
        height: f32,
        fill_color: &str,
        stroke_color: &str,
    ) -> std::fmt::Result {
        let half_w = width / 2.0;
        let half_h = height / 2.0;
        match self {
            NodeShape::Rectangle => write!(
                svg,
                "  <rect x=\"{:.1}\" y=\"{:.1}\" width=\"{:.1}\" height=\"{:.1}\" rx=\"8\" ry=\"8\" fill=\"{}\" stroke=\"{}\" stroke-width=\"2\" />\n",
                position.x - half_w,
                position.y - half_h,
                width,
                height,
                fill_color,
                stroke_color
            ),
            NodeShape::Stadium => write!(
                svg,
                "  <rect x=\"{:.1}\" y=\"{:.1}\" width=\"{:.1}\" height=\"{:.1}\" rx=\"30\" ry=\"30\" fill=\"{}\" stroke=\"{}\" stroke-width=\"2\" />\n",
                position.x - half_w,
                position.y - half_h,
                width,
                height,
                fill_color,
                stroke_color
            ),
            NodeShape::Circle => write!(
                svg,
                "  <ellipse cx=\"{:.1}\" cy=\"{:.1}\" rx=\"{:.1}\" ry=\"{:.1}\" fill=\"{}\" stroke=\"{}\" stroke-width=\"2\" />\n",
                position.x, position.y, half_w, half_h, fill_color, stroke_color
            ),
            NodeShape::DoubleCircle => {
                write!(
                    svg,
                    "  <ellipse cx=\"{:.1}\" cy=\"{:.1}\" rx=\"{:.1}\" ry=\"{:.1}\" fill=\"{}\" stroke=\"{}\" stroke-width=\"2\" />\n",
                    position.x, position.y, half_w, half_h, fill_color, stroke_color
                )?;
                write!(
                    svg,
                    "  <ellipse cx=\"{:.1}\" cy=\"{:.1}\" rx=\"{:.1}\" ry=\"{:.1}\" fill=\"none\" stroke=\"{}\" stroke-width=\"2\" />\n",
                    position.x,
                    position.y,
                    (half_w - 6.0).max(half_w * 0.65),
                    (half_h - 6.0).max(half_h * 0.65),
                    stroke_color
                )
            }
            NodeShape::Diamond => {
                let points = format_points(&[
                    (position.x, position.y - half_h),
                    (position.x + half_w, position.y),
                    (position.x, position.y + half_h),
                    (position.x - half_w, position.y),
                ]);
                write!(
                    svg,
                    "  <polygon points=\"{}\" fill=\"{}\" stroke=\"{}\" stroke-width=\"2\" />\n",
                    points, fill_color, stroke_color
                )
            }
            NodeShape::Subroutine => {
                let left = position.x - half_w;
                let top = position.y - half_h;
                let right = position.x + half_w;
                let bottom = position.y + half_h;
                let inset = 12.0;
                write!(
                    svg,
                    "  <rect x=\"{:.1}\" y=\"{:.1}\" width=\"{:.1}\" height=\"{:.1}\" rx=\"8\" ry=\"8\" fill=\"{}\" stroke=\"{}\" stroke-width=\"2\" />\n",
                    left, top, width, height, fill_color, stroke_color
                )?;
                write!(
                    svg,
                    "  <line x1=\"{:.1}\" y1=\"{:.1}\" x2=\"{:.1}\" y2=\"{:.1}\" stroke=\"{}\" stroke-width=\"2\" />\n",
                    left + inset,
                    top,
                    left + inset,
                    bottom,
                    stroke_color
                )?;
                write!(
                    svg,
                    "  <line x1=\"{:.1}\" y1=\"{:.1}\" x2=\"{:.1}\" y2=\"{:.1}\" stroke=\"{}\" stroke-width=\"2\" />\n",
                    right - inset,
                    top,
                    right - inset,
                    bottom,
                    stroke_color
                )
            }
            NodeShape::Cylinder => {
                let left = position.x - half_w;
                let right = position.x + half_w;
                let top = position.y - half_h;
                let bottom = position.y + half_h;
                let rx = half_w;
                let ry = height / 6.0;
                let top_center = top + ry;
                let bottom_center = bottom - ry;
                write!(
                    svg,
                    "  <path d=\"M{:.1},{:.1} A{:.1},{:.1} 0 0 1 {:.1},{:.1} L{:.1},{:.1} A{:.1},{:.1} 0 0 1 {:.1},{:.1} Z\" fill=\"{}\" stroke=\"{}\" stroke-width=\"2\" />\n",
                    left,
                    top_center,
                    rx,
                    ry,
                    right,
                    top_center,
                    right,
                    bottom_center,
                    rx,
                    ry,
                    left,
                    bottom_center,
                    fill_color,
                    stroke_color
                )?;
                write!(
                    svg,
                    "  <path d=\"M{:.1},{:.1} A{:.1},{:.1} 0 0 1 {:.1},{:.1}\" fill=\"none\" stroke=\"{}\" stroke-width=\"2\" />\n",
                    left, top_center, rx, ry, right, top_center, stroke_color
                )
            }
            NodeShape::Hexagon => {
                let offset = width * 0.25;
                let points = format_points(&[
                    (position.x - half_w + offset, position.y - half_h),
                    (position.x + half_w - offset, position.y - half_h),
                    (position.x + half_w, position.y),
                    (position.x + half_w - offset, position.y + half_h),
                    (position.x - half_w + offset, position.y + half_h),
                    (position.x - half_w, position.y),
                ]);
                write!(
                    svg,
                    "  <polygon points=\"{}\" fill=\"{}\" stroke=\"{}\" stroke-width=\"2\" />\n",
                    points, fill_color, stroke_color
                )
            }
            NodeShape::Parallelogram => {
                let skew = height * 0.35;
                let points = format_points(&[
                    (position.x - half_w + skew, position.y - half_h),
                    (position.x + half_w, position.y - half_h),
                    (position.x + half_w - skew, position.y + half_h),
                    (position.x - half_w, position.y + half_h),
                ]);
                write!(
                    svg,
                    "  <polygon points=\"{}\" fill=\"{}\" stroke=\"{}\" stroke-width=\"2\" />\n",
                    points, fill_color, stroke_color
                )
            }
            NodeShape::ParallelogramAlt => {
                let skew = height * 0.35;
                let points = format_points(&[
                    (position.x - half_w, position.y - half_h),
                    (position.x + half_w - skew, position.y - half_h),
                    (position.x + half_w, position.y + half_h),
                    (position.x - half_w + skew, position.y + half_h),
                ]);
                write!(
                    svg,
                    "  <polygon points=\"{}\" fill=\"{}\" stroke=\"{}\" stroke-width=\"2\" />\n",
                    points, fill_color, stroke_color
                )
            }
            NodeShape::Trapezoid => {
                let top_inset = width * 0.22;
                let bottom_inset = width * 0.08;
                let points = format_points(&[
                    (position.x - half_w + top_inset, position.y - half_h),
                    (position.x + half_w - top_inset, position.y - half_h),
                    (position.x + half_w - bottom_inset, position.y + half_h),
                    (position.x - half_w + bottom_inset, position.y + half_h),
                ]);
                write!(
                    svg,
                    "  <polygon points=\"{}\" fill=\"{}\" stroke=\"{}\" stroke-width=\"2\" />\n",
                    points, fill_color, stroke_color
                )
            }
            NodeShape::TrapezoidAlt => {
                let top_inset = width * 0.08;
                let bottom_inset = width * 0.22;
                let points = format_points(&[
                    (position.x - half_w + top_inset, position.y - half_h),
                    (position.x + half_w - top_inset, position.y - half_h),
                    (position.x + half_w - bottom_inset, position.y + half_h),
                    (position.x - half_w + bottom_inset, position.y + half_h),
                ]);
                write!(
                    svg,
                    "  <polygon points=\"{}\" fill=\"{}\" stroke=\"{}\" stroke-width=\"2\" />\n",
                    points, fill_color, stroke_color
                )
            }
            NodeShape::Asymmetric => {
                let skew = height * 0.45;
                let points = format_points(&[
                    (position.x - half_w, position.y - half_h),
                    (position.x + half_w - skew, position.y - half_h),
                    (position.x + half_w, position.y),
                    (position.x + half_w - skew, position.y + half_h),
                    (position.x - half_w, position.y + half_h),
                ]);
                write!(
                    svg,
                    "  <polygon points=\"{}\" fill=\"{}\" stroke=\"{}\" stroke-width=\"2\" />\n",
                    points, fill_color, stroke_color
                )
            }
        }
    }

    fn render_svg_clip_shape(
        &self,
        svg: &mut String,
        position: Point,
        width: f32,
        height: f32,
    ) -> std::fmt::Result {
        let half_w = width / 2.0;
        let half_h = height / 2.0;
        match self {
            NodeShape::Rectangle | NodeShape::Subroutine => write!(
                svg,
                "      <rect x=\"{:.1}\" y=\"{:.1}\" width=\"{:.1}\" height=\"{:.1}\" rx=\"8\" ry=\"8\" />\n",
                position.x - half_w,
                position.y - half_h,
                width,
                height
            ),
            NodeShape::Stadium => write!(
                svg,
                "      <rect x=\"{:.1}\" y=\"{:.1}\" width=\"{:.1}\" height=\"{:.1}\" rx=\"30\" ry=\"30\" />\n",
                position.x - half_w,
                position.y - half_h,
                width,
                height
            ),
            NodeShape::Circle | NodeShape::DoubleCircle => write!(
                svg,
                "      <ellipse cx=\"{:.1}\" cy=\"{:.1}\" rx=\"{:.1}\" ry=\"{:.1}\" />\n",
                position.x, position.y, half_w, half_h
            ),
            NodeShape::Diamond => {
                let points = format_points(&[
                    (position.x, position.y - half_h),
                    (position.x + half_w, position.y),
                    (position.x, position.y + half_h),
                    (position.x - half_w, position.y),
                ]);
                write!(svg, "      <polygon points=\"{}\" />\n", points)
            }
            NodeShape::Cylinder => {
                let left = position.x - half_w;
                let right = position.x + half_w;
                let top = position.y - half_h;
                let bottom = position.y + half_h;
                let rx = half_w;
                let ry = height / 6.0;
                let top_center = top + ry;
                let bottom_center = bottom - ry;
                write!(
                    svg,
                    "      <path d=\"M{:.1},{:.1} A{:.1},{:.1} 0 0 1 {:.1},{:.1} L{:.1},{:.1} A{:.1},{:.1} 0 0 1 {:.1},{:.1} Z\" />\n",
                    left,
                    top_center,
                    rx,
                    ry,
                    right,
                    top_center,
                    right,
                    bottom_center,
                    rx,
                    ry,
                    left,
                    bottom_center
                )
            }
            NodeShape::Hexagon => {
                let offset = width * 0.25;
                let points = format_points(&[
                    (position.x - half_w + offset, position.y - half_h),
                    (position.x + half_w - offset, position.y - half_h),
                    (position.x + half_w, position.y),
                    (position.x + half_w - offset, position.y + half_h),
                    (position.x - half_w + offset, position.y + half_h),
                    (position.x - half_w, position.y),
                ]);
                write!(svg, "      <polygon points=\"{}\" />\n", points)
            }
            NodeShape::Parallelogram => {
                let skew = height * 0.35;
                let points = format_points(&[
                    (position.x - half_w + skew, position.y - half_h),
                    (position.x + half_w, position.y - half_h),
                    (position.x + half_w - skew, position.y + half_h),
                    (position.x - half_w, position.y + half_h),
                ]);
                write!(svg, "      <polygon points=\"{}\" />\n", points)
            }
            NodeShape::ParallelogramAlt => {
                let skew = height * 0.35;
                let points = format_points(&[
                    (position.x - half_w, position.y - half_h),
                    (position.x + half_w - skew, position.y - half_h),
                    (position.x + half_w, position.y + half_h),
                    (position.x - half_w + skew, position.y + half_h),
                ]);
                write!(svg, "      <polygon points=\"{}\" />\n", points)
            }
            NodeShape::Trapezoid => {
                let top_inset = width * 0.22;
                let bottom_inset = width * 0.08;
                let points = format_points(&[
                    (position.x - half_w + top_inset, position.y - half_h),
                    (position.x + half_w - top_inset, position.y - half_h),
                    (position.x + half_w - bottom_inset, position.y + half_h),
                    (position.x - half_w + bottom_inset, position.y + half_h),
                ]);
                write!(svg, "      <polygon points=\"{}\" />\n", points)
            }
            NodeShape::TrapezoidAlt => {
                let top_inset = width * 0.08;
                let bottom_inset = width * 0.22;
                let points = format_points(&[
                    (position.x - half_w + top_inset, position.y - half_h),
                    (position.x + half_w - top_inset, position.y - half_h),
                    (position.x + half_w - bottom_inset, position.y + half_h),
                    (position.x - half_w + bottom_inset, position.y + half_h),
                ]);
                write!(svg, "      <polygon points=\"{}\" />\n", points)
            }
            NodeShape::Asymmetric => {
                let skew = height * 0.45;
                let points = format_points(&[
                    (position.x - half_w, position.y - half_h),
                    (position.x + half_w - skew, position.y - half_h),
                    (position.x + half_w, position.y),
                    (position.x + half_w - skew, position.y + half_h),
                    (position.x - half_w, position.y + half_h),
                ]);
                write!(svg, "      <polygon points=\"{}\" />\n", points)
            }
        }
    }

    fn render_svg_outline(
        &self,
        svg: &mut String,
        position: Point,
        width: f32,
        height: f32,
        stroke_color: &str,
    ) -> std::fmt::Result {
        let half_w = width / 2.0;
        let half_h = height / 2.0;
        match self {
            NodeShape::Rectangle | NodeShape::Subroutine => {
                write!(
                    svg,
                    "  <rect x=\"{:.1}\" y=\"{:.1}\" width=\"{:.1}\" height=\"{:.1}\" rx=\"8\" ry=\"8\" fill=\"none\" stroke=\"{}\" stroke-width=\"2\" />\n",
                    position.x - half_w,
                    position.y - half_h,
                    width,
                    height,
                    stroke_color
                )?;
                if matches!(self, NodeShape::Subroutine) {
                    let inset = 12.0;
                    write!(
                        svg,
                        "  <line x1=\"{:.1}\" y1=\"{:.1}\" x2=\"{:.1}\" y2=\"{:.1}\" stroke=\"{}\" stroke-width=\"2\" />\n",
                        position.x - half_w + inset,
                        position.y - half_h,
                        position.x - half_w + inset,
                        position.y + half_h,
                        stroke_color
                    )?;
                    write!(
                        svg,
                        "  <line x1=\"{:.1}\" y1=\"{:.1}\" x2=\"{:.1}\" y2=\"{:.1}\" stroke=\"{}\" stroke-width=\"2\" />\n",
                        position.x + half_w - inset,
                        position.y - half_h,
                        position.x + half_w - inset,
                        position.y + half_h,
                        stroke_color
                    )?;
                }
                Ok(())
            }
            NodeShape::Stadium => write!(
                svg,
                "  <rect x=\"{:.1}\" y=\"{:.1}\" width=\"{:.1}\" height=\"{:.1}\" rx=\"30\" ry=\"30\" fill=\"none\" stroke=\"{}\" stroke-width=\"2\" />\n",
                position.x - half_w,
                position.y - half_h,
                width,
                height,
                stroke_color
            ),
            NodeShape::Circle | NodeShape::DoubleCircle => {
                write!(
                    svg,
                    "  <ellipse cx=\"{:.1}\" cy=\"{:.1}\" rx=\"{:.1}\" ry=\"{:.1}\" fill=\"none\" stroke=\"{}\" stroke-width=\"2\" />\n",
                    position.x, position.y, half_w, half_h, stroke_color
                )?;
                if matches!(self, NodeShape::DoubleCircle) {
                    let inner_rx = (half_w - 6.0).max(half_w * 0.65);
                    let inner_ry = (half_h - 6.0).max(half_h * 0.65);
                    write!(
                        svg,
                        "  <ellipse cx=\"{:.1}\" cy=\"{:.1}\" rx=\"{:.1}\" ry=\"{:.1}\" fill=\"none\" stroke=\"{}\" stroke-width=\"2\" />\n",
                        position.x, position.y, inner_rx, inner_ry, stroke_color
                    )?;
                }
                Ok(())
            }
            NodeShape::Diamond => {
                let points = format_points(&[
                    (position.x, position.y - half_h),
                    (position.x + half_w, position.y),
                    (position.x, position.y + half_h),
                    (position.x - half_w, position.y),
                ]);
                write!(
                    svg,
                    "  <polygon points=\"{}\" fill=\"none\" stroke=\"{}\" stroke-width=\"2\" />\n",
                    points, stroke_color
                )
            }
            NodeShape::Cylinder => {
                let left = position.x - half_w;
                let right = position.x + half_w;
                let top = position.y - half_h;
                let bottom = position.y + half_h;
                let rx = half_w;
                let ry = height / 6.0;
                let top_center = top + ry;
                let bottom_center = bottom - ry;
                write!(
                    svg,
                    "  <path d=\"M{:.1},{:.1} A{:.1},{:.1} 0 0 1 {:.1},{:.1} L{:.1},{:.1} A{:.1},{:.1} 0 0 1 {:.1},{:.1} Z\" fill=\"none\" stroke=\"{}\" stroke-width=\"2\" />\n",
                    left,
                    top_center,
                    rx,
                    ry,
                    right,
                    top_center,
                    right,
                    bottom_center,
                    rx,
                    ry,
                    left,
                    bottom_center,
                    stroke_color
                )?;
                write!(
                    svg,
                    "  <path d=\"M{:.1},{:.1} A{:.1},{:.1} 0 0 1 {:.1},{:.1}\" fill=\"none\" stroke=\"{}\" stroke-width=\"2\" />\n",
                    left, top_center, rx, ry, right, top_center, stroke_color
                )
            }
            NodeShape::Hexagon => {
                let offset = width * 0.25;
                let points = format_points(&[
                    (position.x - half_w + offset, position.y - half_h),
                    (position.x + half_w - offset, position.y - half_h),
                    (position.x + half_w, position.y),
                    (position.x + half_w - offset, position.y + half_h),
                    (position.x - half_w + offset, position.y + half_h),
                    (position.x - half_w, position.y),
                ]);
                write!(
                    svg,
                    "  <polygon points=\"{}\" fill=\"none\" stroke=\"{}\" stroke-width=\"2\" />\n",
                    points, stroke_color
                )
            }
            NodeShape::Parallelogram => {
                let skew = height * 0.35;
                let points = format_points(&[
                    (position.x - half_w + skew, position.y - half_h),
                    (position.x + half_w, position.y - half_h),
                    (position.x + half_w - skew, position.y + half_h),
                    (position.x - half_w, position.y + half_h),
                ]);
                write!(
                    svg,
                    "  <polygon points=\"{}\" fill=\"none\" stroke=\"{}\" stroke-width=\"2\" />\n",
                    points, stroke_color
                )
            }
            NodeShape::ParallelogramAlt => {
                let skew = height * 0.35;
                let points = format_points(&[
                    (position.x - half_w, position.y - half_h),
                    (position.x + half_w - skew, position.y - half_h),
                    (position.x + half_w, position.y + half_h),
                    (position.x - half_w + skew, position.y + half_h),
                ]);
                write!(
                    svg,
                    "  <polygon points=\"{}\" fill=\"none\" stroke=\"{}\" stroke-width=\"2\" />\n",
                    points, stroke_color
                )
            }
            NodeShape::Trapezoid => {
                let top_inset = width * 0.22;
                let bottom_inset = width * 0.08;
                let points = format_points(&[
                    (position.x - half_w + top_inset, position.y - half_h),
                    (position.x + half_w - top_inset, position.y - half_h),
                    (position.x + half_w - bottom_inset, position.y + half_h),
                    (position.x - half_w + bottom_inset, position.y + half_h),
                ]);
                write!(
                    svg,
                    "  <polygon points=\"{}\" fill=\"none\" stroke=\"{}\" stroke-width=\"2\" />\n",
                    points, stroke_color
                )
            }
            NodeShape::TrapezoidAlt => {
                let top_inset = width * 0.08;
                let bottom_inset = width * 0.22;
                let points = format_points(&[
                    (position.x - half_w + top_inset, position.y - half_h),
                    (position.x + half_w - top_inset, position.y - half_h),
                    (position.x + half_w - bottom_inset, position.y + half_h),
                    (position.x - half_w + bottom_inset, position.y + half_h),
                ]);
                write!(
                    svg,
                    "  <polygon points=\"{}\" fill=\"none\" stroke=\"{}\" stroke-width=\"2\" />\n",
                    points, stroke_color
                )
            }
            NodeShape::Asymmetric => {
                let skew = height * 0.45;
                let points = format_points(&[
                    (position.x - half_w, position.y - half_h),
                    (position.x + half_w - skew, position.y - half_h),
                    (position.x + half_w, position.y),
                    (position.x + half_w - skew, position.y + half_h),
                    (position.x - half_w, position.y + half_h),
                ]);
                write!(
                    svg,
                    "  <polygon points=\"{}\" fill=\"none\" stroke=\"{}\" stroke-width=\"2\" />\n",
                    points, stroke_color
                )
            }
        }
    }
}

impl Direction {
    fn as_token(&self) -> &'static str {
        match self {
            Direction::TopDown => "TD",
            Direction::LeftRight => "LR",
            Direction::BottomTop => "BT",
            Direction::RightLeft => "RL",
        }
    }
}

impl EdgeKind {
    pub fn connector(&self, arrow: EdgeArrowDirection) -> &'static str {
        match (self, arrow) {
            (EdgeKind::Invisible, _) => "~~~",
            (EdgeKind::Thick, EdgeArrowDirection::None) => "===",
            (EdgeKind::Thick, _) => "==>",
            (EdgeKind::Dashed, EdgeArrowDirection::Both) => "<-.->",
            (EdgeKind::Dashed, _) => "-.->",
            (EdgeKind::Solid, EdgeArrowDirection::None) => "---",
            (EdgeKind::Solid, EdgeArrowDirection::Both) => "<-->",
            (EdgeKind::Solid, _) => "-->",
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            EdgeKind::Solid => "solid",
            EdgeKind::Dashed => "dashed",
            EdgeKind::Thick => "thick",
            EdgeKind::Invisible => "invisible",
        }
    }
}

fn normalize_label_lines(label: &str) -> Vec<String> {
    let mut normalized = label.to_string();
    for (pattern, replacement) in [
        ("<br/>", "\n"),
        ("<br />", "\n"),
        ("<br>", "\n"),
        ("<BR/>", "\n"),
        ("<BR />", "\n"),
        ("<BR>", "\n"),
    ] {
        normalized = normalized.replace(pattern, replacement);
    }

    normalized
        .split('\n')
        .map(|line| {
            if line.is_empty() {
                " ".to_string()
            } else {
                line.to_string()
            }
        })
        .collect()
}

fn measure_label_box(lines: &[String]) -> (f32, f32) {
    let mut max_chars = 0_usize;
    for line in lines {
        max_chars = max_chars.max(line.chars().count());
    }

    let width = (EDGE_LABEL_CHAR_WIDTH * max_chars as f32 + EDGE_LABEL_HORIZONTAL_PADDING)
        .max(EDGE_LABEL_MIN_WIDTH);
    let height = (EDGE_LABEL_LINE_HEIGHT * lines.len() as f32 + EDGE_LABEL_VERTICAL_PADDING)
        .max(EDGE_LABEL_MIN_HEIGHT);

    (width, height)
}

fn raw_node_text_width(lines: &[String]) -> f32 {
    let max_chars = lines
        .iter()
        .map(|line| line.chars().count().max(1))
        .max()
        .unwrap_or(1);
    NODE_TEXT_CHAR_WIDTH * max_chars as f32 + NODE_TEXT_HORIZONTAL_PADDING
}

fn raw_node_text_height(lines: &[String]) -> f32 {
    NODE_TEXT_LINE_HEIGHT * lines.len().max(1) as f32 + NODE_TEXT_VERTICAL_PADDING
}

fn compute_node_dimensions_from_lines(shape: NodeShape, lines: &[String]) -> (f32, f32) {
    let mut width = raw_node_text_width(lines).max(NODE_WIDTH);
    let mut height = raw_node_text_height(lines).max(NODE_HEIGHT);

    // Halfway to either tip a diamond only has half its width available.
    // Keep the padded label inside that central rectangle.
    if matches!(shape, NodeShape::Diamond) {
        let text_width = lines
            .iter()
            .map(|line| {
                line.chars()
                    .map(|ch| match ch {
                        'W' | 'M' | '@' => 14.0,
                        c if c.is_ascii() => NODE_TEXT_CHAR_WIDTH,
                        _ => 14.0,
                    })
                    .sum::<f32>()
            })
            .fold(0.0, f32::max);
        width = width.max(2.0 * text_width + 16.0);
        height = (2.0 * raw_node_text_height(lines)).max(88.0);
    }

    if matches!(shape, NodeShape::Circle | NodeShape::DoubleCircle) {
        let size = width.max(height);
        width = size;
        height = size;
    }

    (width, height)
}

fn compute_node_dimensions(shape: NodeShape, label: &str) -> (f32, f32) {
    let lines = normalize_label_lines(label);
    compute_node_dimensions_from_lines(shape, &lines)
}

fn label_center_for_route(route: &[Point]) -> Point {
    if route.is_empty() {
        return Point {
            x: 0.0,
            y: -EDGE_LABEL_VERTICAL_OFFSET,
        };
    }

    let fallback = centroid(route);
    if route.len() <= 2 {
        return Point {
            x: fallback.x,
            y: fallback.y - EDGE_LABEL_VERTICAL_OFFSET,
        };
    }

    let handle_points = &route[1..route.len() - 1];
    if handle_points.is_empty() {
        return Point {
            x: fallback.x,
            y: fallback.y - EDGE_LABEL_VERTICAL_OFFSET,
        };
    }

    if handle_points.len() == 1 {
        return handle_points[0];
    }

    let mut best = handle_points[0];
    let mut best_distance = f32::INFINITY;
    for point in handle_points.iter().copied() {
        let dx = point.x - fallback.x;
        let dy = point.y - fallback.y;
        let distance = (dx * dx + dy * dy).sqrt();
        if distance < best_distance {
            best_distance = distance;
            best = point;
        }
    }

    best
}

fn build_route(start: Point, middle: &[Point], end: Point) -> Vec<Point> {
    let mut route = Vec::with_capacity(middle.len() + 2);
    route.push(start);
    route.extend_from_slice(middle);
    route.push(end);
    route
}

fn side_points(from: Point, to: Point, x: f32) -> [Point; 3] {
    [
        Point { x, y: from.y },
        Point {
            x,
            y: (from.y + to.y) / 2.0,
        },
        Point { x, y: to.y },
    ]
}

fn row_points(from: Point, to: Point, y: f32) -> [Point; 3] {
    [
        Point { x: from.x, y },
        Point {
            x: (from.x + to.x) / 2.0,
            y,
        },
        Point { x: to.x, y },
    ]
}

fn route_length(route: &[Point]) -> f32 {
    route
        .windows(2)
        .map(|points| (points[1].x - points[0].x).abs() + (points[1].y - points[0].y).abs())
        .sum()
}

fn simplify_route(route: &mut Vec<Point>) {
    if route.is_empty() {
        return;
    }

    route.dedup_by(|a, b| points_close(*a, *b));

    if route.len() < 3 {
        return;
    }

    let mut idx = 1;
    while idx + 1 < route.len() {
        let prev = route[idx - 1];
        let current = route[idx];
        let next = route[idx + 1];

        if orientation(prev, current, next).abs() < 1e-3_f32 {
            let within_x = current.x >= prev.x.min(next.x) - 1e-3_f32
                && current.x <= prev.x.max(next.x) + 1e-3_f32;
            let within_y = current.y >= prev.y.min(next.y) - 1e-3_f32
                && current.y <= prev.y.max(next.y) + 1e-3_f32;
            if within_x && within_y {
                route.remove(idx);
                continue;
            }
        }

        idx += 1;
    }
}

fn label_rect_for_route(edge: &Edge, route: &[Point]) -> Option<Rect> {
    let label = edge.label.as_ref()?;
    let lines = normalize_label_lines(label);
    if lines.is_empty() {
        return None;
    }

    let (box_width, box_height) = measure_label_box(&lines);
    let center = label_center_for_route(route);

    Some(Rect {
        min_x: center.x - box_width / 2.0,
        max_x: center.x + box_width / 2.0,
        min_y: center.y - box_height / 2.0,
        max_y: center.y + box_height / 2.0,
    })
}

fn node_rect(center: Point, width: f32, height: f32) -> Rect {
    Rect {
        min_x: center.x - width / 2.0,
        max_x: center.x + width / 2.0,
        min_y: center.y - height / 2.0,
        max_y: center.y + height / 2.0,
    }
}

#[derive(Clone, Copy, Debug)]
struct Rect {
    min_x: f32,
    max_x: f32,
    min_y: f32,
    max_y: f32,
}

impl Rect {
    fn inflate(self, amount: f32) -> Rect {
        Rect {
            min_x: self.min_x - amount,
            max_x: self.max_x + amount,
            min_y: self.min_y - amount,
            max_y: self.max_y + amount,
        }
    }

    fn intersects(&self, other: &Rect) -> bool {
        self.min_x <= other.max_x
            && self.max_x >= other.min_x
            && self.min_y <= other.max_y
            && self.max_y >= other.min_y
    }

    fn contains(&self, point: Point) -> bool {
        let eps = 1e-3_f32;
        point.x >= self.min_x - eps
            && point.x <= self.max_x + eps
            && point.y >= self.min_y - eps
            && point.y <= self.max_y + eps
    }

    fn intersects_segment(&self, a: Point, b: Point) -> bool {
        if self.contains(a) || self.contains(b) {
            return true;
        }

        let top_left = Point {
            x: self.min_x,
            y: self.min_y,
        };
        let top_right = Point {
            x: self.max_x,
            y: self.min_y,
        };
        let bottom_right = Point {
            x: self.max_x,
            y: self.max_y,
        };
        let bottom_left = Point {
            x: self.min_x,
            y: self.max_y,
        };

        let edges = [
            (top_left, top_right),
            (top_right, bottom_right),
            (bottom_right, bottom_left),
            (bottom_left, top_left),
        ];

        edges
            .iter()
            .any(|(p1, p2)| segments_intersect(a, b, *p1, *p2))
    }
}

#[derive(Clone, Copy, Debug)]
struct NodeBoundary {
    center: Point,
    shape: NodeShape,
    rect: Rect,
    width: f32,
    height: f32,
}

impl NodeBoundary {
    fn new(center: Point, node: &Node) -> Self {
        Self {
            center,
            shape: node.shape,
            rect: node_rect(center, node.width, node.height),
            width: node.width,
            height: node.height,
        }
    }

    fn contains_point(&self, point: Point) -> bool {
        match self.shape {
            NodeShape::Circle | NodeShape::DoubleCircle => {
                let rx = self.width / 2.0;
                let ry = self.height / 2.0;
                if rx <= 0.0 || ry <= 0.0 {
                    return false;
                }
                let norm_x = (point.x - self.center.x) / rx;
                let norm_y = (point.y - self.center.y) / ry;
                norm_x * norm_x + norm_y * norm_y <= 1.0 + 1e-3_f32
            }
            NodeShape::Diamond => {
                let half_w = self.width / 2.0;
                let half_h = self.height / 2.0;
                if half_w <= 0.0 || half_h <= 0.0 {
                    return false;
                }
                let dx = (point.x - self.center.x).abs() / half_w;
                let dy = (point.y - self.center.y).abs() / half_h;
                dx + dy <= 1.0 + 1e-3_f32
            }
            _ => self.rect.contains(point),
        }
    }
}

fn trim_route_endpoints(
    path: &mut Vec<Point>,
    from_bounds: &NodeBoundary,
    to_bounds: &NodeBoundary,
) {
    if path.len() < 2 {
        return;
    }

    if from_bounds.contains_point(path[0]) {
        if let Some(trimmed) = clip_segment_exit_with_shape(path[0], path[1], from_bounds, false) {
            path[0] = trimmed;
        }
    }

    if path.len() < 2 {
        return;
    }

    let last = path.len() - 1;
    if to_bounds.contains_point(path[last]) {
        if let Some(trimmed) =
            clip_segment_exit_with_shape(path[last], path[last - 1], to_bounds, true)
        {
            path[last] = trimmed;
        }
    }
}

fn clip_segment_exit_with_shape(
    start: Point,
    next: Point,
    bounds: &NodeBoundary,
    extend_outward: bool,
) -> Option<Point> {
    match bounds.shape {
        NodeShape::Circle | NodeShape::DoubleCircle => {
            clip_segment_exit_circle(start, next, bounds, extend_outward)
        }
        NodeShape::Diamond => clip_segment_exit_diamond(start, next, bounds, extend_outward),
        _ => clip_segment_exit_rect(start, next, bounds.rect, extend_outward),
    }
}

fn clip_segment_exit_rect(
    start: Point,
    next: Point,
    rect: Rect,
    extend_outward: bool,
) -> Option<Point> {
    let dx = next.x - start.x;
    let dy = next.y - start.y;
    let distance = (dx * dx + dy * dy).sqrt();
    if distance <= f32::EPSILON {
        return None;
    }

    let mut candidates = Vec::new();
    if dx.abs() > f32::EPSILON {
        let target_x = if dx > 0.0 { rect.max_x } else { rect.min_x };
        let t = (target_x - start.x) / dx;
        if t >= 0.0 && t <= 1.0 {
            let y = start.y + t * dy;
            if y >= rect.min_y - 1e-3_f32 && y <= rect.max_y + 1e-3_f32 {
                candidates.push(t);
            }
        }
    }
    if dy.abs() > f32::EPSILON {
        let target_y = if dy > 0.0 { rect.max_y } else { rect.min_y };
        let t = (target_y - start.y) / dy;
        if t >= 0.0 && t <= 1.0 {
            let x = start.x + t * dx;
            if x >= rect.min_x - 1e-3_f32 && x <= rect.max_x + 1e-3_f32 {
                candidates.push(t);
            }
        }
    }

    if candidates.is_empty() {
        return None;
    }

    let mut t_exit = candidates
        .into_iter()
        .fold(1.0_f32, |acc, t| acc.min(t.max(f32::EPSILON)));
    t_exit = t_exit.clamp(0.0, 1.0);

    let mut point = Point {
        x: start.x + t_exit * dx,
        y: start.y + t_exit * dy,
    };

    if extend_outward {
        let dir_x = dx / distance;
        let dir_y = dy / distance;
        point.x += dir_x * EDGE_ARROW_EXTENSION;
        point.y += dir_y * EDGE_ARROW_EXTENSION;
    }

    Some(point)
}

fn clip_segment_exit_circle(
    start: Point,
    next: Point,
    bounds: &NodeBoundary,
    extend_outward: bool,
) -> Option<Point> {
    let dx = next.x - start.x;
    let dy = next.y - start.y;
    let distance = (dx * dx + dy * dy).sqrt();
    if distance <= f32::EPSILON {
        return None;
    }

    let rx = bounds.width / 2.0;
    let ry = bounds.height / 2.0;
    let sx = start.x - bounds.center.x;
    let sy = start.y - bounds.center.y;

    let a = (dx * dx) / (rx * rx) + (dy * dy) / (ry * ry);
    if a.abs() <= f32::EPSILON {
        return None;
    }

    let b = 2.0 * ((sx * dx) / (rx * rx) + (sy * dy) / (ry * ry));
    let c = (sx * sx) / (rx * rx) + (sy * sy) / (ry * ry) - 1.0;

    let discriminant = b * b - 4.0 * a * c;
    if discriminant < 0.0 {
        return None;
    }

    let sqrt_disc = discriminant.sqrt();
    let mut candidates = Vec::new();
    let t0 = (-b + sqrt_disc) / (2.0 * a);
    let t1 = (-b - sqrt_disc) / (2.0 * a);
    if t0 >= 0.0 && t0 <= 1.0 {
        candidates.push(t0);
    }
    if t1 >= 0.0 && t1 <= 1.0 {
        candidates.push(t1);
    }

    if candidates.is_empty() {
        return None;
    }

    let mut t_exit = candidates
        .into_iter()
        .fold(1.0_f32, |acc, t| acc.min(t.max(f32::EPSILON)));
    t_exit = t_exit.clamp(0.0, 1.0);

    let mut point = Point {
        x: start.x + t_exit * dx,
        y: start.y + t_exit * dy,
    };

    if extend_outward {
        let dir_x = dx / distance;
        let dir_y = dy / distance;
        point.x += dir_x * EDGE_ARROW_EXTENSION;
        point.y += dir_y * EDGE_ARROW_EXTENSION;
    }

    Some(point)
}

fn clip_segment_exit_diamond(
    start: Point,
    next: Point,
    bounds: &NodeBoundary,
    extend_outward: bool,
) -> Option<Point> {
    let dx = next.x - start.x;
    let dy = next.y - start.y;
    let distance = (dx * dx + dy * dy).sqrt();
    if distance <= f32::EPSILON {
        return None;
    }

    let half_w = bounds.width / 2.0;
    let half_h = bounds.height / 2.0;
    let top = Point {
        x: bounds.center.x,
        y: bounds.center.y - half_h,
    };
    let right = Point {
        x: bounds.center.x + half_w,
        y: bounds.center.y,
    };
    let bottom = Point {
        x: bounds.center.x,
        y: bounds.center.y + half_h,
    };
    let left = Point {
        x: bounds.center.x - half_w,
        y: bounds.center.y,
    };

    let edges = [(top, right), (right, bottom), (bottom, left), (left, top)];

    let mut best_t: Option<f32> = None;
    for (edge_start, edge_end) in edges {
        if let Some(t) = segment_intersection_param(start, next, edge_start, edge_end) {
            if t >= 0.0 && t <= 1.0 {
                let t = t.max(f32::EPSILON);
                best_t = Some(best_t.map_or(t, |current| current.min(t)));
            }
        }
    }

    let t_exit = match best_t {
        Some(t) => t.clamp(0.0, 1.0),
        None => return None,
    };

    let mut point = Point {
        x: start.x + t_exit * dx,
        y: start.y + t_exit * dy,
    };

    if extend_outward {
        let dir_x = dx / distance;
        let dir_y = dy / distance;
        point.x += dir_x * EDGE_ARROW_EXTENSION;
        point.y += dir_y * EDGE_ARROW_EXTENSION;
    }

    Some(point)
}

fn segment_intersection_param(
    start: Point,
    next: Point,
    edge_start: Point,
    edge_end: Point,
) -> Option<f32> {
    let r = Point {
        x: next.x - start.x,
        y: next.y - start.y,
    };
    let s = Point {
        x: edge_end.x - edge_start.x,
        y: edge_end.y - edge_start.y,
    };

    let denom = r.x * s.y - r.y * s.x;
    if denom.abs() < 1e-6_f32 {
        return None;
    }

    let qp = Point {
        x: edge_start.x - start.x,
        y: edge_start.y - start.y,
    };

    let t = (qp.x * s.y - qp.y * s.x) / denom;
    let u = (qp.x * r.y - qp.y * r.x) / denom;

    if t >= 0.0 && t <= 1.0 && u >= 0.0 && u <= 1.0 {
        Some(t)
    } else {
        None
    }
}

fn count_route_intersections(
    route: &[Point],
    existing_routes: &HashMap<String, Vec<Point>>,
) -> usize {
    existing_routes
        .values()
        .filter(|other| routes_intersect(route, other))
        .count()
}

fn routes_intersect(a: &[Point], b: &[Point]) -> bool {
    for segment_a in a.windows(2) {
        for segment_b in b.windows(2) {
            if shares_endpoint(segment_a[0], segment_a[1], segment_b[0], segment_b[1]) {
                continue;
            }
            if segments_intersect(segment_a[0], segment_a[1], segment_b[0], segment_b[1]) {
                return true;
            }
        }
    }
    false
}

fn shares_endpoint(a1: Point, a2: Point, b1: Point, b2: Point) -> bool {
    points_close(a1, b1) || points_close(a1, b2) || points_close(a2, b1) || points_close(a2, b2)
}

fn segments_intersect(a1: Point, a2: Point, b1: Point, b2: Point) -> bool {
    let o1 = orientation(a1, a2, b1);
    let o2 = orientation(a1, a2, b2);
    let o3 = orientation(b1, b2, a1);
    let o4 = orientation(b1, b2, a2);

    if o1 * o2 < 0.0 && o3 * o4 < 0.0 {
        return true;
    }

    if o1.abs() < 1e-3_f32 && on_segment(a1, a2, b1) {
        return true;
    }
    if o2.abs() < 1e-3_f32 && on_segment(a1, a2, b2) {
        return true;
    }
    if o3.abs() < 1e-3_f32 && on_segment(b1, b2, a1) {
        return true;
    }
    if o4.abs() < 1e-3_f32 && on_segment(b1, b2, a2) {
        return true;
    }

    false
}

fn orientation(a: Point, b: Point, c: Point) -> f32 {
    (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x)
}

fn on_segment(a: Point, b: Point, c: Point) -> bool {
    let eps = 1e-3_f32;
    c.x >= a.x.min(b.x) - eps
        && c.x <= a.x.max(b.x) + eps
        && c.y >= a.y.min(b.y) - eps
        && c.y <= a.y.max(b.y) + eps
}

fn points_close(a: Point, b: Point) -> bool {
    let dx = a.x - b.x;
    let dy = a.y - b.y;
    (dx * dx + dy * dy).sqrt() < 1e-2_f32
}

pub fn align_geometry(
    positions: &HashMap<String, Point>,
    routes: &HashMap<String, Vec<Point>>,
    edges: &[Edge],
    subgraphs: &[Subgraph],
    nodes: &HashMap<String, Node>,
) -> Result<Geometry> {
    align_geometry_with_margin(
        positions,
        routes,
        edges,
        subgraphs,
        nodes,
        None,
        LAYOUT_MARGIN,
    )
}

/// SVG's default miter limit: a sharp corner reaches at most this many half strokes out.
const MITER_LIMIT: f32 = 4.0;

fn edge_stroke_width(kind: EdgeKind) -> f32 {
    match kind {
        EdgeKind::Solid | EdgeKind::Dashed => 2.0,
        EdgeKind::Thick => 4.0,
        EdgeKind::Invisible => 0.0,
    }
}

/// How far the 2px border of a node is painted outside of its box.
fn node_border_overflow(shape: NodeShape) -> f32 {
    match shape {
        NodeShape::Rectangle
        | NodeShape::Stadium
        | NodeShape::Circle
        | NodeShape::DoubleCircle
        | NodeShape::Subroutine
        | NodeShape::Cylinder => 1.0,
        NodeShape::Diamond
        | NodeShape::Hexagon
        | NodeShape::Parallelogram
        | NodeShape::ParallelogramAlt
        | NodeShape::Trapezoid
        | NodeShape::TrapezoidAlt
        | NodeShape::Asymmetric => MITER_LIMIT,
    }
}

/// Bounds of an edge including its stroke and arrowheads.
fn painted_route_bounds(
    route: &[Point],
    kind: EdgeKind,
    arrow: EdgeArrowDirection,
) -> Option<Rect> {
    let stroke_width = edge_stroke_width(kind);
    if stroke_width <= 0.0 {
        return None;
    }

    // The arrowheads are 6 strokes wide
    let arrow_overflow = stroke_width * 3.0;
    let last = route.len().saturating_sub(1);
    let mut bounds = None;
    for (index, point) in route.iter().enumerate() {
        let overflow = if (index == 0 && arrow.marker_start())
            || (index == last && arrow.marker_end())
        {
            arrow_overflow
        } else if index == 0 || index == last {
            stroke_width / 2.0
        } else {
            let axis_aligned =
                |other: Point| (point.x - other.x).abs() < 0.05 || (point.y - other.y).abs() < 0.05;
            if axis_aligned(route[index - 1]) && axis_aligned(route[index + 1]) {
                stroke_width / 2.0
            } else {
                stroke_width / 2.0 * MITER_LIMIT
            }
        };
        expand_bounds(&mut bounds, node_rect(*point, 0.0, 0.0).inflate(overflow));
    }
    bounds
}

/// `margin` is measured from the layout bounds. It grows where needed so that strokes
/// painted outside of those bounds still fit on the canvas.
fn align_geometry_with_margin(
    positions: &HashMap<String, Point>,
    routes: &HashMap<String, Vec<Point>>,
    edges: &[Edge],
    subgraphs: &[Subgraph],
    nodes: &HashMap<String, Node>,
    overrides: Option<&LayoutOverrides>,
    margin: f32,
) -> Result<Geometry> {
    if !margin.is_finite() || margin < 0.0 {
        bail!("margin must be zero or greater");
    }
    if positions.is_empty() {
        bail!("diagram does not declare any nodes");
    }

    let mut min_x = f32::MAX;
    let mut max_x = f32::MIN;
    let mut min_y = f32::MAX;
    let mut max_y = f32::MIN;

    let fallback_width = nodes
        .values()
        .map(|node| node.width)
        .fold(NODE_WIDTH, f32::max);
    let fallback_height = nodes
        .values()
        .map(|node| node.height)
        .fold(NODE_HEIGHT, f32::max);

    for (id, point) in positions {
        let (width, height) = nodes
            .get(id)
            .map(|node| (node.width, node.height))
            .unwrap_or((fallback_width, fallback_height));
        min_x = min_x.min(point.x - width / 2.0);
        max_x = max_x.max(point.x + width / 2.0);
        min_y = min_y.min(point.y - height / 2.0);
        max_y = max_y.max(point.y + height / 2.0);
    }

    for path in routes.values() {
        for point in path {
            min_x = min_x.min(point.x);
            max_x = max_x.max(point.x);
            min_y = min_y.min(point.y);
            max_y = max_y.max(point.y);
        }
    }

    for edge in edges {
        if let Some(label) = &edge.label {
            let identifier = edge_identifier(edge);
            let route = routes
                .get(&identifier)
                .ok_or_else(|| anyhow!("missing geometry for edge '{identifier}'"))?;

            let lines = normalize_label_lines(label);
            if lines.is_empty() {
                continue;
            }

            let (box_width, box_height) = measure_label_box(&lines);
            let center = label_center_for_route(route);
            let half_w = box_width / 2.0;
            let half_h = box_height / 2.0;

            min_x = min_x.min(center.x - half_w);
            max_x = max_x.max(center.x + half_w);
            min_y = min_y.min(center.y - half_h);
            max_y = max_y.max(center.y + half_h);
        }
    }

    let unshifted_subgraphs = compute_subgraph_visuals(subgraphs, positions, nodes, routes);
    for sg in &unshifted_subgraphs {
        min_x = min_x.min(sg.x);
        max_x = max_x.max(sg.x + sg.width);
        min_y = min_y.min(sg.y);
        max_y = max_y.max(sg.y + sg.height);
    }

    if min_x > max_x || min_y > max_y {
        bail!("unable to compute diagram bounds");
    }

    let mut painted = Rect {
        min_x,
        max_x,
        min_y,
        max_y,
    };
    let mut include = |rect: Rect| {
        painted.min_x = painted.min_x.min(rect.min_x);
        painted.max_x = painted.max_x.max(rect.max_x);
        painted.min_y = painted.min_y.min(rect.min_y);
        painted.max_y = painted.max_y.max(rect.max_y);
    };
    for (id, point) in positions {
        if let Some(node) = nodes.get(id) {
            let overflow = node_border_overflow(node.shape);
            include(node_rect(*point, node.width, node.height).inflate(overflow));
        }
    }
    for edge in edges {
        let identifier = edge_identifier(edge);
        let Some(route) = routes.get(&identifier) else {
            continue;
        };
        let style = overrides.and_then(|overrides| overrides.edge_styles.get(&identifier));
        let kind = style.and_then(|style| style.line).unwrap_or(edge.kind);
        let arrow = style.and_then(|style| style.arrow).unwrap_or(edge.arrow);
        if let Some(bounds) = painted_route_bounds(route, kind, arrow) {
            include(bounds);
        }
        if let Some(label) = &edge.label {
            let lines = normalize_label_lines(label);
            if !lines.is_empty() {
                let (box_width, box_height) = measure_label_box(&lines);
                let center = label_center_for_route(route);
                include(node_rect(center, box_width, box_height).inflate(0.5));
            }
        }
    }
    for sg in &unshifted_subgraphs {
        include(
            Rect {
                min_x: sg.x,
                max_x: sg.x + sg.width,
                min_y: sg.y,
                max_y: sg.y + sg.height,
            }
            .inflate(1.0),
        );
    }

    let shift_x = margin.max(min_x - painted.min_x) - min_x;
    let shift_y = margin.max(min_y - painted.min_y) - min_y;

    // The size is rounded when it is written, so round up to not cut off the last pixel
    let width =
        ((max_x - min_x).max(fallback_width) + margin * 2.0).max((painted.max_x + shift_x).ceil());
    let height =
        ((max_y - min_y).max(fallback_height) + margin * 2.0).max((painted.max_y + shift_y).ceil());
    if !width.is_finite() || !height.is_finite() {
        bail!("diagram dimensions are not finite; try a smaller margin");
    }

    let mut shifted_positions = HashMap::new();
    for (id, point) in positions {
        shifted_positions.insert(
            id.clone(),
            Point {
                x: point.x + shift_x,
                y: point.y + shift_y,
            },
        );
    }

    let mut shifted_routes = HashMap::new();
    for (id, path) in routes {
        let mut shifted = Vec::with_capacity(path.len());
        for point in path {
            shifted.push(Point {
                x: point.x + shift_x,
                y: point.y + shift_y,
            });
        }
        shifted_routes.insert(id.clone(), shifted);
    }

    let shifted_subgraphs = unshifted_subgraphs
        .into_iter()
        .map(|mut sg| {
            sg.x += shift_x;
            sg.y += shift_y;
            sg.label_x += shift_x;
            sg.label_y += shift_y;
            sg
        })
        .collect();

    Ok(Geometry {
        positions: shifted_positions,
        edges: shifted_routes,
        subgraphs: shifted_subgraphs,
        width,
        height,
    })
}

fn compute_subgraph_visuals(
    subgraphs: &[Subgraph],
    positions: &HashMap<String, Point>,
    definitions: &HashMap<String, Node>,
    routes: &HashMap<String, Vec<Point>>,
) -> Vec<SubgraphVisual> {
    let mut visuals = Vec::new();
    let fallback_height = definitions
        .values()
        .map(|node| node.height)
        .fold(NODE_HEIGHT, f32::max);
    for subgraph in subgraphs {
        collect_subgraph_visual(
            subgraph,
            positions,
            definitions,
            fallback_height,
            &mut visuals,
            0,
            None,
        );
    }

    for visual in visuals.iter_mut().filter(|visual| visual.depth == 0) {
        let label_width = NODE_TEXT_CHAR_WIDTH * visual.label.chars().count() as f32;
        let label_bounds = Rect {
            min_x: visual.label_x,
            max_x: visual.label_x + label_width,
            min_y: visual.y,
            max_y: visual.y + SUBGRAPH_LABEL_AREA,
        };
        if routes
            .values()
            .any(|route| route_intersects_rect(route, label_bounds))
        {
            visual.label_x = visual.x + visual.width - SUBGRAPH_LABEL_INSET_X - label_width;
        }
    }

    visuals.sort_by(|a, b| {
        a.depth
            .cmp(&b.depth)
            .then_with(|| a.order.cmp(&b.order))
            .then_with(|| a.id.cmp(&b.id))
    });
    visuals
}

fn collect_subgraph_visual(
    subgraph: &Subgraph,
    positions: &HashMap<String, Point>,
    definitions: &HashMap<String, Node>,
    fallback_height: f32,
    visuals: &mut Vec<SubgraphVisual>,
    depth: usize,
    parent_id: Option<&str>,
) -> Option<Rect> {
    let mut bounds: Option<Rect> = None;

    for child in &subgraph.children {
        if let Some(child_bounds) = collect_subgraph_visual(
            child,
            positions,
            definitions,
            fallback_height,
            visuals,
            depth + 1,
            Some(&subgraph.id),
        ) {
            expand_bounds(&mut bounds, child_bounds);
        }
    }

    for node_id in &subgraph.nodes {
        if let (Some(position), Some(node)) = (positions.get(node_id), definitions.get(node_id)) {
            expand_bounds(&mut bounds, node_rect(*position, node.width, node.height));
        }
    }

    let mut bounds = match bounds {
        Some(bounds) => bounds,
        None => return None,
    };

    bounds.min_x -= SUBGRAPH_PADDING;
    bounds.max_x += SUBGRAPH_PADDING;
    bounds.min_y -= SUBGRAPH_PADDING;
    bounds.max_y += SUBGRAPH_PADDING;

    let mut outer = bounds;
    outer.min_y -= SUBGRAPH_LABEL_AREA;

    let mut width = outer.max_x - outer.min_x;
    let mut height = outer.max_y - outer.min_y;

    let min_width = NODE_WIDTH + SUBGRAPH_PADDING * 2.0;
    if width < min_width {
        let delta = (min_width - width) / 2.0;
        outer.min_x -= delta;
        outer.max_x += delta;
    }

    let min_height = fallback_height + SUBGRAPH_PADDING * 2.0 + SUBGRAPH_LABEL_AREA;
    if height < min_height {
        let delta = (min_height - height) / 2.0;
        outer.min_y -= delta;
        outer.max_y += delta;
    }

    width = outer.max_x - outer.min_x;
    height = outer.max_y - outer.min_y;

    let visual = SubgraphVisual {
        id: subgraph.id.clone(),
        label: subgraph.label.clone(),
        x: outer.min_x,
        y: outer.min_y,
        width,
        height,
        label_x: outer.min_x + SUBGRAPH_LABEL_INSET_X,
        label_y: outer.min_y + SUBGRAPH_LABEL_TEXT_BASELINE,
        depth,
        order: subgraph.order,
        parent_id: parent_id.map(|value| value.to_string()),
    };

    visuals.push(visual);

    Some(Rect {
        min_x: outer.min_x,
        max_x: outer.max_x,
        min_y: outer.min_y,
        max_y: outer.max_y,
    })
}

fn expand_bounds(target: &mut Option<Rect>, rect: Rect) {
    if let Some(existing) = target.as_mut() {
        existing.min_x = existing.min_x.min(rect.min_x);
        existing.max_x = existing.max_x.max(rect.max_x);
        existing.min_y = existing.min_y.min(rect.min_y);
        existing.max_y = existing.max_y.max(rect.max_y);
    } else {
        *target = Some(rect);
    }
}

fn compute_canvas_size_for_positions(
    positions: &HashMap<String, Point>,
    nodes: &HashMap<String, Node>,
) -> CanvasSize {
    let fallback_width = nodes
        .values()
        .map(|node| node.width)
        .fold(NODE_WIDTH, f32::max);
    let fallback_height = nodes
        .values()
        .map(|node| node.height)
        .fold(NODE_HEIGHT, f32::max);

    if positions.is_empty() {
        return CanvasSize {
            width: START_OFFSET * 2.0 + fallback_width,
            height: START_OFFSET * 2.0 + fallback_height,
        };
    }

    let mut min_x = f32::MAX;
    let mut max_x = f32::MIN;
    let mut min_y = f32::MAX;
    let mut max_y = f32::MIN;

    for (id, point) in positions {
        let (width, height) = nodes
            .get(id)
            .map(|node| (node.width, node.height))
            .unwrap_or((fallback_width, fallback_height));
        min_x = min_x.min(point.x - width / 2.0);
        max_x = max_x.max(point.x + width / 2.0);
        min_y = min_y.min(point.y - height / 2.0);
        max_y = max_y.max(point.y + height / 2.0);
    }

    let width = (max_x - min_x).max(fallback_width) + LAYOUT_MARGIN * 2.0;
    let height = (max_y - min_y).max(fallback_height) + LAYOUT_MARGIN * 2.0;

    CanvasSize { width, height }
}

fn subgraph_nodes(subgraph: &Subgraph) -> HashSet<String> {
    let mut nodes: HashSet<_> = subgraph.nodes.iter().cloned().collect();
    for child in &subgraph.children {
        nodes.extend(subgraph_nodes(child));
    }
    nodes
}

fn group_bounds(
    ids: &HashSet<String>,
    positions: &HashMap<String, Point>,
    nodes: &HashMap<String, Node>,
) -> Option<Rect> {
    let mut bounds = None;
    for id in ids {
        if let (Some(position), Some(node)) = (positions.get(id), nodes.get(id)) {
            expand_bounds(&mut bounds, node_rect(*position, node.width, node.height));
        }
    }
    bounds
}

fn padded_group_bounds(bounds: Rect) -> Rect {
    Rect {
        min_x: bounds.min_x - SUBGRAPH_PADDING,
        max_x: bounds.max_x + SUBGRAPH_PADDING,
        min_y: bounds.min_y - SUBGRAPH_PADDING - SUBGRAPH_LABEL_AREA,
        max_y: bounds.max_y + SUBGRAPH_PADDING,
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

fn slot_center(ids: &[&str], slots: &HashMap<&str, f32>) -> f32 {
    let (min, max) = ids
        .iter()
        .map(|id| slots[id])
        .fold((f32::INFINITY, f32::NEG_INFINITY), |(min, max), slot| {
            (min.min(slot), max.max(slot))
        });
    (min + max) / 2.0
}

fn measure_subtree<'a>(
    id: &'a str,
    children: &HashMap<&'a str, Vec<&'a str>>,
    widths: &mut HashMap<&'a str, f32>,
) -> f32 {
    if let Some(width) = widths.get(id) {
        return *width;
    }
    let descendants = &children[id];
    let width = descendants
        .iter()
        .map(|child| measure_subtree(child, children, widths))
        .sum::<f32>()
        .max(1.0);
    widths.insert(id, width);
    width
}

fn place_subtree<'a>(
    id: &'a str,
    center: f32,
    depth: usize,
    children: &HashMap<&'a str, Vec<&'a str>>,
    widths: &HashMap<&'a str, f32>,
    slots: &mut HashMap<&'a str, (f32, usize)>,
) {
    slots.insert(id, (center, depth));
    let descendants = &children[id];
    let span = descendants.iter().map(|child| widths[child]).sum::<f32>();
    let mut cursor = center - span / 2.0;
    for child in descendants {
        let width = widths[child];
        place_subtree(
            child,
            cursor + width / 2.0,
            depth + 1,
            children,
            widths,
            slots,
        );
        cursor += width;
    }
}

pub fn centroid(points: &[Point]) -> Point {
    if points.is_empty() {
        return Point { x: 0.0, y: 0.0 };
    }

    let (sum_x, sum_y) = points.iter().fold((0.0_f32, 0.0_f32), |acc, point| {
        (acc.0 + point.x, acc.1 + point.y)
    });
    let count = points.len() as f32;
    Point {
        x: sum_x / count,
        y: sum_y / count,
    }
}

pub fn edge_identifier(edge: &Edge) -> String {
    let base = legacy_edge_identifier(edge);
    match &edge.label {
        Some(label) => format!("{base} |{label}|"),
        None => base,
    }
}

pub(crate) fn legacy_edge_identifier(edge: &Edge) -> String {
    format!(
        "{} {} {}",
        edge.from,
        edge.kind.connector(edge.arrow),
        edge.to
    )
}

fn parse_graph_header(line: &str) -> Result<Direction> {
    let mut parts = line.split_whitespace();
    let keyword = parts
        .next()
        .ok_or_else(|| anyhow!("empty header line"))?
        .to_ascii_lowercase();

    if keyword != "graph" && keyword != "flowchart" {
        bail!("diagram must start with 'graph' or 'flowchart', found '{keyword}'");
    }

    let direction_token = parts.next().unwrap_or("TD").trim().to_ascii_uppercase();
    let direction = match direction_token.as_str() {
        "TD" | "TB" => Direction::TopDown,
        "BT" => Direction::BottomTop,
        "LR" => Direction::LeftRight,
        "RL" => Direction::RightLeft,
        other => {
            bail!("unsupported direction '{other}' in header; supported values are TD, BT, LR, RL")
        }
    };

    Ok(direction)
}

fn extract_mermaid_diagram_source(source: &str) -> String {
    if starts_with_supported_diagram_header(source) {
        return source.to_string();
    }

    let mut in_mermaid_fence = false;
    let mut block_lines: Vec<String> = Vec::new();

    for line in source.lines() {
        let trimmed = line.trim();

        if !in_mermaid_fence {
            if let Some(info) = trimmed.strip_prefix("```") {
                let language = info.trim().to_ascii_lowercase();
                if language.starts_with("mermaid") {
                    in_mermaid_fence = true;
                    block_lines.clear();
                }
            }
            continue;
        }

        if trimmed.starts_with("```") {
            let candidate = block_lines.join("\n");
            if starts_with_supported_diagram_header(&candidate) {
                let mut normalized = candidate;
                if !normalized.ends_with('\n') {
                    normalized.push('\n');
                }
                return normalized;
            }
            in_mermaid_fence = false;
            block_lines.clear();
            continue;
        }

        block_lines.push(line.to_string());
    }

    source.to_string()
}

fn starts_with_supported_diagram_header(source: &str) -> bool {
    let mut in_frontmatter = false;

    for line in source.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("%%") {
            continue;
        }

        if trimmed == "---" {
            in_frontmatter = !in_frontmatter;
            continue;
        }

        if in_frontmatter {
            continue;
        }

        let keyword = trimmed
            .split_whitespace()
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        return matches!(keyword.as_str(), "graph" | "flowchart" | "gantt");
    }

    false
}

fn parse_gantt_diagram(lines: Vec<String>, original_source: &str) -> Result<Diagram> {
    let mut nodes: HashMap<String, Node> = HashMap::new();
    let mut order: Vec<String> = Vec::new();
    let mut edges: Vec<Edge> = Vec::new();
    let mut edge_keys: HashSet<(String, String)> = HashSet::new();
    let mut node_membership: HashMap<String, Vec<String>> = HashMap::new();
    let mut top_subgraphs: Vec<SubgraphBuilder> = Vec::new();
    let mut seen_subgraph_ids: HashSet<String> = HashSet::new();
    let mut current_section: Option<usize> = None;
    let mut logical_id_to_node: HashMap<String, String> = HashMap::new();
    let mut pending_after: Vec<(String, String)> = Vec::new();
    let mut pending_until: Vec<(String, String)> = Vec::new();
    let mut previous_task_id: Option<String> = None;
    let mut timings = Vec::new();
    let mut generated_task_counter = 0_usize;
    let mut in_frontmatter = false;
    let mut title: Option<String> = None;
    let mut date_format = "YYYY-MM-DD".to_string();
    let mut gantt_tasks: Vec<GanttTask> = Vec::new();
    let mut gantt_start_by_id: HashMap<String, f64> = HashMap::new();
    let mut gantt_end_by_id: HashMap<String, f64> = HashMap::new();

    for raw_line in lines {
        let mut line = raw_line.trim();
        if line.is_empty() || line.starts_with("%%") {
            continue;
        }

        if line == "---" {
            in_frontmatter = !in_frontmatter;
            continue;
        }

        if in_frontmatter {
            continue;
        }

        line = line.trim_end_matches(';').trim();
        if line.is_empty() {
            continue;
        }

        if let Some(section_label) = line
            .strip_prefix("section")
            .filter(|s| s.starts_with(char::is_whitespace))
        {
            let label = section_label.trim();
            if !label.is_empty() {
                let base_id = normalize_subgraph_id(label);
                let mut id = base_id.clone();
                let mut dedupe = 1_usize;
                while !seen_subgraph_ids.insert(id.clone()) {
                    dedupe += 1;
                    id = format!("{}_{}", base_id, dedupe);
                }
                let order_idx = top_subgraphs.len();
                top_subgraphs.push(SubgraphBuilder::new(id, label.to_string(), order_idx));
                current_section = Some(order_idx);
            }
            continue;
        }

        let lower = line.to_ascii_lowercase();
        if let Some(raw_title) = line.strip_prefix("title") {
            let parsed = raw_title.trim();
            if !parsed.is_empty() {
                title = Some(parsed.to_string());
            }
            continue;
        }

        if let Some(raw_df) = line.strip_prefix("dateFormat") {
            let parsed = raw_df.trim();
            if !parsed.is_empty() {
                date_format = parsed.to_string();
            }
            continue;
        }

        if lower.starts_with("title ")
            || lower.starts_with("dateformat ")
            || lower.starts_with("axisformat ")
            || lower.starts_with("excludes ")
            || lower.starts_with("includes ")
            || lower.starts_with("tickinterval ")
            || lower.starts_with("todaymarker ")
            || lower.starts_with("weekend ")
            || lower.starts_with("weekday ")
            || lower.starts_with("click ")
            || lower.starts_with("inclusivenddates")
            || lower.starts_with("inclusiveenddates")
            || lower.starts_with("acctitle:")
            || lower.starts_with("accdescr:")
            || lower.starts_with("accdescription:")
        {
            continue;
        }

        let Some((task_title_raw, metadata_raw)) = line.split_once(':') else {
            continue;
        };

        let task_title = task_title_raw.trim();
        if task_title.is_empty() {
            continue;
        }

        let metadata_tokens: Vec<String> = metadata_raw
            .split(',')
            .map(str::trim)
            .filter(|segment| !segment.is_empty())
            .map(ToString::to_string)
            .collect();

        let mut idx = 0_usize;
        let mut saw_milestone = false;
        let mut saw_vert = false;
        while idx < metadata_tokens.len() {
            let token = metadata_tokens[idx].to_ascii_lowercase();
            let is_tag = matches!(
                token.as_str(),
                "active" | "done" | "crit" | "milestone" | "milestore" | "vert"
            );
            if !is_tag {
                break;
            }
            if token == "milestone" || token == "milestore" {
                saw_milestone = true;
            }
            if token == "vert" {
                saw_vert = true;
            }
            idx += 1;
        }

        let descriptors = &metadata_tokens[idx..];
        let (explicit_task_id, after_refs, until_refs, has_explicit_start) =
            parse_gantt_metadata(descriptors);

        generated_task_counter += 1;
        let base_node_id = explicit_task_id
            .clone()
            .unwrap_or_else(|| format!("task_{}", generated_task_counter));
        let node_id = make_unique_node_id(&base_node_id, &nodes);
        let shape = if saw_milestone {
            NodeShape::DoubleCircle
        } else if saw_vert {
            NodeShape::Diamond
        } else {
            NodeShape::Rectangle
        };
        let (width, height) = compute_node_dimensions(shape, task_title);

        nodes.insert(
            node_id.clone(),
            Node {
                label: task_title.to_string(),
                shape,
                image: None,
                width,
                height,
            },
        );
        order.push(node_id.clone());

        if let Some(section_idx) = current_section {
            if let Some(section) = top_subgraphs.get_mut(section_idx) {
                section.nodes.push(node_id.clone());
                node_membership.insert(node_id.clone(), vec![section.id.clone()]);
            }
        } else {
            node_membership.insert(node_id.clone(), Vec::new());
        }

        if let Some(explicit) = explicit_task_id {
            logical_id_to_node.insert(explicit, node_id.clone());
        }
        logical_id_to_node.insert(node_id.clone(), node_id.clone());

        let (_, start, end) = parse_gantt_timing_descriptors(descriptors);
        timings.push((start, end));
        gantt_tasks.push(GanttTask {
            id: node_id.clone(),
            label: task_title.to_string(),
            section_index: current_section.unwrap_or(0),
            start_day: 0.,
            end_day: 0.,
            milestone: saw_milestone,
        });

        if !after_refs.is_empty() {
            for dep in after_refs {
                if let Some(from_node) = logical_id_to_node.get(&dep) {
                    push_gantt_edge(&mut edges, &mut edge_keys, from_node, &node_id);
                } else {
                    pending_after.push((dep, node_id.clone()));
                }
            }
        } else if !has_explicit_start {
            if let Some(previous) = &previous_task_id {
                push_gantt_edge(&mut edges, &mut edge_keys, previous, &node_id);
            }
        }

        for dep in until_refs {
            if let Some(target_node) = logical_id_to_node.get(&dep) {
                push_gantt_edge(&mut edges, &mut edge_keys, &node_id, target_node);
            } else {
                pending_until.push((node_id.clone(), dep));
            }
        }

        previous_task_id = Some(node_id);
    }

    // Resolve starts independently: "until" needs the target's start even if
    // its finish is still pending. Each pass must resolve at least one endpoint.
    while gantt_end_by_id.len() < gantt_tasks.len() {
        let before = gantt_start_by_id.len() + gantt_end_by_id.len();
        for (i, task) in gantt_tasks.iter_mut().enumerate() {
            if gantt_end_by_id.contains_key(&task.id) {
                continue;
            }
            let (start, end) = &timings[i];
            let start_day = match start {
                Some(expr) => resolve_gantt_start_expr(expr, &date_format, &gantt_end_by_id),
                None if i == 0 => Some(0.),
                None => gantt_end_by_id.get(&order[i - 1]).copied(),
            };
            let Some(start_day) = start_day else { continue };
            task.start_day = start_day;
            gantt_start_by_id.insert(task.id.clone(), start_day);
            let end_day = match end.as_deref() {
                None => Some(start_day + 1.),
                Some("0") if task.milestone => Some(start_day),
                Some(expr) => {
                    resolve_gantt_end_expr(expr, &date_format, start_day, &gantt_start_by_id)
                }
            };
            if let Some(day) = end_day {
                task.end_day = if day <= start_day {
                    start_day + 0.2
                } else {
                    day
                };
                gantt_end_by_id.insert(task.id.clone(), task.end_day);
            }
        }
        if before == gantt_start_by_id.len() + gantt_end_by_id.len() {
            let task = gantt_tasks
                .iter()
                .find(|t| !gantt_end_by_id.contains_key(&t.id))
                .unwrap();
            bail!(
                "invalid date, missing reference or cyclic dependency for task '{}'",
                task.id
            );
        }
    }

    for (dependency_id, target_node_id) in pending_after {
        if let Some(from_node_id) = logical_id_to_node.get(&dependency_id) {
            push_gantt_edge(&mut edges, &mut edge_keys, from_node_id, &target_node_id);
        }
    }

    for (from_node_id, dependency_id) in pending_until {
        if let Some(to_node_id) = logical_id_to_node.get(&dependency_id) {
            push_gantt_edge(&mut edges, &mut edge_keys, &from_node_id, to_node_id);
        }
    }

    if nodes.is_empty() {
        bail!("gantt diagram does not declare any tasks");
    }

    let sections = if top_subgraphs.is_empty() {
        vec!["Tasks".to_string()]
    } else {
        top_subgraphs.iter().map(|s| s.label.clone()).collect()
    };

    Ok(Diagram {
        kind: DiagramKind::Gantt(GanttData {
            title,
            date_format,
            sections,
            tasks: gantt_tasks,
            original_source: original_source.to_string(),
        }),
        direction: Direction::LeftRight,
        nodes,
        order,
        edges,
        subgraphs: top_subgraphs
            .into_iter()
            .map(SubgraphBuilder::into_subgraph)
            .collect(),
        node_membership,
    })
}

fn parse_gantt_timing_descriptors(
    descriptors: &[String],
) -> (Option<String>, Option<String>, Option<String>) {
    let values: Vec<String> = descriptors
        .iter()
        .map(|segment| segment.trim())
        .filter(|segment| !segment.is_empty())
        .map(ToString::to_string)
        .collect();

    match values.len() {
        0 => (None, None, None),
        1 => (None, None, Some(values[0].clone())),
        2 => (None, Some(values[0].clone()), Some(values[1].clone())),
        _ => (
            Some(values[0].clone()),
            Some(values[1].clone()),
            Some(values[2].clone()),
        ),
    }
}

fn resolve_gantt_start_expr(
    expr: &str,
    date_format: &str,
    known_ends: &HashMap<String, f64>,
) -> Option<f64> {
    if let Some(rest) = strip_prefix_case_insensitive(expr.trim(), "after") {
        let mut latest: Option<f64> = None;
        for dep in rest.split_whitespace() {
            let end = known_ends.get(dep)?;
            latest = Some(match latest {
                Some(current) => current.max(*end),
                None => *end,
            });
        }
        return latest;
    }

    parse_gantt_datetime(expr, date_format)
}

fn resolve_gantt_end_expr(
    expr: &str,
    date_format: &str,
    start_day: f64,
    known_starts: &HashMap<String, f64>,
) -> Option<f64> {
    let trimmed = expr.trim();

    if let Some(rest) = strip_prefix_case_insensitive(trimmed, "until") {
        let mut earliest: Option<f64> = None;
        for dep in rest.split_whitespace() {
            let start = known_starts.get(dep)?;
            earliest = Some(match earliest {
                Some(current) => current.min(*start),
                None => *start,
            });
        }
        return earliest;
    }

    if let Some(duration_days) = parse_gantt_duration_days(trimmed) {
        return Some(start_day + duration_days.max(0.0));
    }

    parse_gantt_datetime(trimmed, date_format)
}

fn parse_gantt_datetime(value: &str, date_format: &str) -> Option<f64> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return None;
    }

    if date_format.eq_ignore_ascii_case("YYYY-MM-DD") {
        return parse_yyyy_mm_dd(trimmed);
    }

    if date_format.eq_ignore_ascii_case("HH:mm:ss") {
        return parse_hh_mm_ss(trimmed);
    }

    if date_format == "x" {
        return trimmed.parse::<f64>().ok().map(|ms| ms / 86_400_000.0);
    }

    if date_format == "X" {
        return trimmed.parse::<f64>().ok().map(|s| s / 86_400.0);
    }

    if date_format.eq_ignore_ascii_case("D") {
        return trimmed.parse::<f64>().ok();
    }

    if date_format.eq_ignore_ascii_case("ss") {
        return trimmed.parse::<f64>().ok().map(|s| s / 86_400.0);
    }

    parse_yyyy_mm_dd(trimmed)
}

fn parse_yyyy_mm_dd(value: &str) -> Option<f64> {
    let mut parts = value.split('-');
    let year = parts.next()?.parse::<i32>().ok()?;
    let month = parts.next()?.parse::<u32>().ok()?;
    let day = parts.next()?.parse::<u32>().ok()?;
    if parts.next().is_some() || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let days = days_from_civil(year, month, day);
    (civil_from_days(days) == (year, month, day)).then_some(days as f64)
}

fn parse_hh_mm_ss(value: &str) -> Option<f64> {
    let mut parts = value.split(':');
    let h = parts.next()?.parse::<f64>().ok()?;
    let m = parts.next()?.parse::<f64>().ok()?;
    let s = parts.next()?.parse::<f64>().ok()?;
    Some((h * 3600.0 + m * 60.0 + s) / 86_400.0)
}

fn parse_gantt_duration_days(value: &str) -> Option<f64> {
    let trimmed = value.trim().to_ascii_lowercase();
    let units = [
        ("millisecond", 1.0 / 86_400_000.0),
        ("second", 1.0 / 86_400.0),
        ("minute", 1.0 / 1_440.0),
        ("hour", 1.0 / 24.0),
        ("day", 1.0),
        ("week", 7.0),
        ("month", 30.0),
        ("ms", 1.0 / 86_400_000.0),
        ("s", 1.0 / 86_400.0),
        ("m", 1.0 / 1_440.0),
        ("h", 1.0 / 24.0),
        ("d", 1.0),
        ("w", 7.0),
    ];

    for (suffix, factor) in units {
        if let Some(number) = trimmed.strip_suffix(suffix) {
            if let Ok(parsed) = number.trim().parse::<f64>() {
                return Some(parsed * factor);
            }
        }
    }

    None
}

// Keep axis labels compact without discarding seconds from saved tasks.
fn format_gantt_tick(day: f64, date_format: &str) -> String {
    let mut label = format_gantt_day(day, date_format);
    if date_format.eq_ignore_ascii_case("HH:mm:ss") {
        label.truncate(5);
    }
    label
}

pub(crate) fn format_gantt_day(day: f64, date_format: &str) -> String {
    if date_format.eq_ignore_ascii_case("YYYY-MM-DD") {
        let rounded = day.round() as i64;
        let (year, month, day_of_month) = civil_from_days(rounded);
        return format!("{year:04}-{month:02}-{day_of_month:02}");
    }

    if date_format.eq_ignore_ascii_case("HH:mm:ss") {
        let seconds = (day.fract() * 86_400.0).round().max(0.0) as i64;
        let h = (seconds / 3600) % 24;
        let m = (seconds / 60) % 60;
        return format!("{h:02}:{m:02}:{:02}", seconds % 60);
    }

    if date_format == "x" {
        return (day * 86_400_000.).round().to_string();
    }
    if date_format == "X" || date_format.eq_ignore_ascii_case("ss") {
        return format!("{:.6}", day * 86400.)
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_string();
    }
    format!("{day:.2}")
}

fn days_from_civil(year: i32, month: u32, day: u32) -> i64 {
    let y = year as i64 - if month <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m = month as i64;
    let d = day as i64;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(days_since_unix_epoch: i64) -> (i32, u32, u32) {
    let z = days_since_unix_epoch + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    let year = y + if month <= 2 { 1 } else { 0 };
    (year as i32, month as u32, day as u32)
}

fn parse_gantt_metadata(
    descriptors: &[String],
) -> (Option<String>, Vec<String>, Vec<String>, bool) {
    let mut explicit_task_id: Option<String> = None;
    let mut after_refs: Vec<String> = Vec::new();
    let mut until_refs: Vec<String> = Vec::new();
    let mut has_explicit_start = false;

    for token in descriptors {
        let trimmed = token.trim();
        if trimmed.is_empty() {
            continue;
        }

        if let Some(rest) = strip_prefix_case_insensitive(trimmed, "after") {
            has_explicit_start = true;
            after_refs.extend(
                rest.split_whitespace()
                    .filter(|value| !value.is_empty())
                    .map(ToString::to_string),
            );
            continue;
        }

        if let Some(rest) = strip_prefix_case_insensitive(trimmed, "until") {
            until_refs.extend(
                rest.split_whitespace()
                    .filter(|value| !value.is_empty())
                    .map(ToString::to_string),
            );
            continue;
        }

        if trimmed.eq_ignore_ascii_case("after") {
            has_explicit_start = true;
            continue;
        }

        if trimmed.eq_ignore_ascii_case("until") {
            continue;
        }

        if looks_like_gantt_temporal_expression(trimmed) {
            has_explicit_start = true;
            continue;
        }

        if explicit_task_id.is_none() {
            explicit_task_id = Some(trimmed.to_string());
        }
    }

    (explicit_task_id, after_refs, until_refs, has_explicit_start)
}

fn strip_prefix_case_insensitive<'a>(input: &'a str, prefix: &str) -> Option<&'a str> {
    if input.len() < prefix.len() {
        return None;
    }

    let (head, tail) = input.split_at(prefix.len());
    if !head.eq_ignore_ascii_case(prefix) {
        return None;
    }

    let rest = tail.trim_start();
    if rest.is_empty() { None } else { Some(rest) }
}

fn looks_like_gantt_temporal_expression(token: &str) -> bool {
    let trimmed = token.trim();
    if trimmed.is_empty() {
        return false;
    }

    if trimmed
        .chars()
        .all(|ch| ch.is_ascii_digit() || ch == '.' || ch == '-' || ch == ':' || ch == '/')
    {
        return true;
    }

    let lower = trimmed.to_ascii_lowercase();
    let duration_units = [
        "millisecond",
        "second",
        "minute",
        "hour",
        "day",
        "week",
        "month",
        "ms",
        "s",
        "m",
        "h",
        "d",
        "w",
    ];
    if duration_units.iter().any(|unit| {
        lower.ends_with(unit)
            && lower[..lower.len() - unit.len()]
                .trim()
                .parse::<f32>()
                .is_ok()
    }) {
        return true;
    }

    lower.contains('-') || lower.contains(':') || lower.contains('/')
}

fn make_unique_node_id(base: &str, nodes: &HashMap<String, Node>) -> String {
    if !nodes.contains_key(base) {
        return base.to_string();
    }

    let mut counter = 2_usize;
    loop {
        let candidate = format!("{}_{}", base, counter);
        if !nodes.contains_key(&candidate) {
            return candidate;
        }
        counter += 1;
    }
}

fn push_gantt_edge(
    edges: &mut Vec<Edge>,
    edge_keys: &mut HashSet<(String, String)>,
    from: &str,
    to: &str,
) {
    if from == to {
        return;
    }

    let key = (from.to_string(), to.to_string());
    if !edge_keys.insert(key.clone()) {
        return;
    }

    edges.push(Edge {
        from: key.0,
        to: key.1,
        label: None,
        kind: EdgeKind::Solid,
        arrow: EdgeArrowDirection::Forward,
    });
}

/// Splits a line on `;` statement separators that are outside double quotes.
fn split_statements(line: &str) -> Vec<String> {
    let mut statements = vec![String::new()];
    let mut in_quotes = false;
    for ch in line.chars() {
        match ch {
            '"' => in_quotes = !in_quotes,
            ';' if !in_quotes => {
                statements.push(String::new());
                continue;
            }
            _ => {}
        }
        statements.last_mut().unwrap().push(ch);
    }
    statements
}

fn parse_subgraph_header(raw: &str) -> Result<(String, String)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        bail!("subgraph declaration missing identifier");
    }

    if let Some(start) = trimmed.find('[') {
        if trimmed.ends_with(']') && start < trimmed.len() - 1 {
            let id_part = trimmed[..start].trim();
            if id_part.is_empty() {
                bail!("subgraph identifier cannot be empty");
            }
            let label_part = trimmed[start + 1..trimmed.len() - 1]
                .trim()
                .trim_matches('"');
            let label = if label_part.is_empty() {
                id_part
            } else {
                label_part
            };
            return Ok((normalize_subgraph_id(id_part), label.to_string()));
        }
    }

    if trimmed.starts_with('"') && trimmed.ends_with('"') && trimmed.len() >= 2 {
        let label = trimmed[1..trimmed.len() - 1].trim();
        if label.is_empty() {
            bail!("subgraph label cannot be empty");
        }
        return Ok((normalize_subgraph_id(label), label.to_string()));
    }

    Ok((normalize_subgraph_id(trimmed), trimmed.to_string()))
}

fn normalize_subgraph_id(raw: &str) -> String {
    let mut id = raw.trim().to_string();
    if id.is_empty() {
        id = "subgraph".to_string();
    }
    id.chars()
        .map(|ch| if ch.is_whitespace() { '_' } else { ch })
        .collect()
}

fn parse_image_comment(line: &str) -> Result<Option<(String, NodeImage)>> {
    let Some(rest) = line.strip_prefix(IMAGE_COMMENT_PREFIX) else {
        return Ok(None);
    };

    let mut parts = rest.trim_start().split_whitespace();
    let node_id = parts
        .next()
        .ok_or_else(|| anyhow!("image comment missing node identifier"))?;
    let mime_type = parts
        .next()
        .ok_or_else(|| anyhow!("image comment missing MIME type"))?;

    let mut padding = 0.0_f32;
    let mut payload_tokens = Vec::new();
    for token in parts {
        if let Some(value) = token.strip_prefix("padding=") {
            let parsed = value.parse::<f32>().map_err(|err| {
                anyhow!("invalid padding value '{value}' for node '{node_id}': {err}")
            })?;
            padding = parsed.max(0.0);
        } else {
            payload_tokens.push(token);
        }
    }

    let encoded_payload = payload_tokens.join("");
    if encoded_payload.is_empty() {
        bail!("image comment missing base64 payload");
    }

    let data = BASE64_STANDARD
        .decode(encoded_payload.as_bytes())
        .map_err(|err| anyhow!("failed to decode base64 image payload for '{node_id}': {err}"))?;

    let (width, height) = decode_image_dimensions(mime_type, &data)?;

    Ok(Some((
        node_id.to_string(),
        NodeImage {
            mime_type: mime_type.to_string(),
            data,
            width,
            height,
            padding,
        },
    )))
}

pub(crate) fn decode_image_dimensions(mime_type: &str, data: &[u8]) -> Result<(u32, u32)> {
    match mime_type {
        "image/png" => parse_png_dimensions(data),
        other => bail!("unsupported node image mime type '{other}'"),
    }
}

fn apply_image_to_node(node: &mut Node, mut image: NodeImage) {
    if image.padding.is_nan() || !image.padding.is_finite() {
        image.padding = 0.0;
    }
    if image.padding < 0.0 {
        image.padding = 0.0;
    }

    let aspect = if image.width == 0 {
        1.0
    } else {
        image.height.max(1) as f32 / image.width.max(1) as f32
    };

    let label_lines = normalize_label_lines(&node.label);
    let label_line_count = label_lines.len().max(1);
    let label_height = NODE_LABEL_HEIGHT.max(label_line_count as f32 * NODE_TEXT_LINE_HEIGHT);
    let text_width = raw_node_text_width(&label_lines);

    let base_width = node.width.max(text_width).max(NODE_WIDTH);
    let available_width = (base_width - image.padding * 2.0).max(1.0);
    let image_height = (available_width * aspect).max(1.0);
    let mut total_height =
        (label_height + image_height + image.padding * 2.0).max(label_height + 1.0);
    total_height = total_height.max(NODE_HEIGHT);

    let mut final_width = base_width;
    let mut final_height = total_height;
    if matches!(node.shape, NodeShape::Circle | NodeShape::DoubleCircle) {
        let size = final_width.max(final_height);
        final_width = size;
        final_height = size;
    }

    node.width = final_width;
    node.height = final_height;
    node.image = Some(image);
}

fn parse_png_dimensions(data: &[u8]) -> Result<(u32, u32)> {
    const PNG_SIGNATURE: [u8; 8] = [137, 80, 78, 71, 13, 10, 26, 10];
    if data.len() < 33 {
        bail!("png image payload too small to contain header");
    }

    if data[..8] != PNG_SIGNATURE {
        bail!("node image payload is not a png file");
    }

    let length = u32::from_be_bytes(data[8..12].try_into()?);
    if &data[12..16] != b"IHDR" {
        bail!("png image missing IHDR chunk");
    }

    if length < 8 {
        bail!("png IHDR chunk is truncated");
    }

    let chunk_end = 16_usize + length as usize;
    if chunk_end > data.len() {
        bail!("png IHDR chunk extends beyond payload");
    }

    let width = u32::from_be_bytes(data[16..20].try_into()?);
    let height = u32::from_be_bytes(data[20..24].try_into()?);

    if width == 0 || height == 0 {
        bail!("png image must have non-zero dimensions");
    }

    Ok((width, height))
}

fn record_node_membership(
    node_id: &str,
    subgraph_stack: &mut [SubgraphBuilder],
    node_membership: &mut HashMap<String, Vec<String>>,
) {
    let node_id_string = node_id.to_string();
    let membership = node_membership.entry(node_id_string.clone()).or_default();
    if subgraph_stack.is_empty() || !membership.is_empty() {
        return;
    }
    membership.extend(subgraph_stack.iter().map(|sg| sg.id.clone()));

    subgraph_stack
        .last_mut()
        .unwrap()
        .nodes
        .push(node_id_string);
}

fn prune_node_from_subgraphs(subgraphs: &mut Vec<Subgraph>, node_id: &str) -> bool {
    subgraphs.retain_mut(|subgraph| {
        subgraph.nodes.retain(|id| id != node_id);
        prune_node_from_subgraphs(&mut subgraph.children, node_id);
        !subgraph.nodes.is_empty() || !subgraph.children.is_empty()
    });
    !subgraphs.is_empty()
}

fn parse_node_line(
    line: &str,
    nodes: &mut HashMap<String, Node>,
    order: &mut Vec<String>,
    node_membership: &mut HashMap<String, Vec<String>>,
    subgraph_stack: &mut Vec<SubgraphBuilder>,
) -> Result<bool> {
    let spec = match NodeSpec::parse(line) {
        Ok(spec) => spec,
        Err(_) => return Ok(false),
    };

    let (id, _) = insert_node_spec(spec, nodes, order);
    record_node_membership(&id, subgraph_stack, node_membership);

    Ok(true)
}

// Byte offsets of syntax outside quoted text, node shapes and edge labels.
fn syntax_offsets(line: &str) -> impl Iterator<Item = usize> + '_ {
    let mut quoted = false;
    let mut escaped = false;
    let mut pipe = false;
    let mut depth = 0usize;
    line.char_indices().filter_map(move |(i, ch)| {
        if escaped {
            escaped = false;
            return None;
        }
        match ch {
            '\\' if quoted => escaped = true,
            '"' => quoted = !quoted,
            _ if quoted => (),
            '|' if depth == 0 => pipe = !pipe,
            _ if pipe => (),
            '[' | '(' | '{' => depth += 1,
            ']' | ')' | '}' => depth = depth.saturating_sub(1),
            _ if depth == 0 => return Some(i),
            _ => (),
        }
        None
    })
}

#[test]
fn grouped_chains_respect_quoted_delimiters() {
    let d = Diagram::parse(
        r#"graph TD; A -->|"x|y"| B --> C & D["a & b"]
 E["x --> y"]"#,
    )
    .unwrap();
    assert_eq!(d.nodes.len(), 5);
    assert_eq!(d.edges.len(), 3);
    assert_eq!(d.edges[0].label.as_deref(), Some("x|y"));
    assert_eq!(d.edges[1].from, "B");
    assert_eq!(d.edges[2].to, "D");
    assert_eq!(Diagram::parse(&d.to_definition()).unwrap().edges.len(), 3);
}

fn node_group(text: &str) -> Vec<&str> {
    let mut start = 0;
    let mut group = Vec::new();
    for offset in syntax_offsets(text).filter(|&i| text[i..].starts_with('&')) {
        group.push(text[start..offset].trim());
        start = offset + 1;
    }
    group.push(text[start..].trim());
    group
}

fn parse_edge_line(
    line: &str,
    nodes: &mut HashMap<String, Node>,
    order: &mut Vec<String>,
    node_membership: &mut HashMap<String, Vec<String>>,
    subgraph_stack: &mut Vec<SubgraphBuilder>,
) -> Result<Vec<Edge>> {
    let mut consumed = 0;
    let mut connectors = syntax_offsets(line)
        .filter_map(|i| {
            if i < consumed {
                return None;
            }
            let tail = &line[i..];
            let pattern = ["-.->", "-->", "---"]
                .into_iter()
                .find(|p| tail.starts_with(p))?;
            consumed = i + pattern.len();
            Some((i, pattern))
        })
        .peekable();
    let mut result = Vec::new();
    let mut start = 0;
    while let Some((i, pattern)) = connectors.next() {
        let end = connectors.peek().map_or(line.len(), |&(j, _)| j);
        let mut left = line[start..i].trim();
        let mut right = line[i + pattern.len()..end].trim();
        let mut label = None;
        if let Some(rest) = right.strip_prefix('|') {
            let mut quoted = false;
            let mut escaped = false;
            let close = rest
                .find(|ch| {
                    if escaped {
                        escaped = false;
                        return false;
                    }
                    match ch {
                        '\\' if quoted => escaped = true,
                        '"' => quoted = !quoted,
                        '|' if !quoted => return true,
                        _ => (),
                    }
                    false
                })
                .ok_or_else(|| anyhow!("edge label missing closing '|' in line: '{line}'"))?;
            label = Some(rest[..close].trim().trim_matches('"').to_string());
            right = rest[close + 1..].trim();
        }
        if left.is_empty() || right.is_empty() {
            bail!("missing endpoint in {line}");
        }
        start = line[..end].trim_end().len() - right.len();
        // The middle node may also introduce the next inline edge label.
        if connectors.peek().is_some() {
            if let Some((from, _)) = extract_inline_label(right, "--") {
                right = &right[..from.len()];
            }
            right = right.trim_end_matches('<').trim_end();
        }
        if label.is_none() && pattern != "-.->" {
            if let Some((from, text)) = extract_inline_label(left, "--") {
                left = &left[..from.len()];
                label = Some(text);
            }
        }
        let arrow = if pattern == "---" {
            EdgeArrowDirection::None
        } else if let Some(rest) = left.strip_suffix('<') {
            left = rest.trim_end();
            EdgeArrowDirection::Both
        } else {
            EdgeArrowDirection::Forward
        };
        let kind = if pattern == "-.->" {
            EdgeKind::Dashed
        } else {
            EdgeKind::Solid
        };
        let mut intern = |raw: &str| -> Result<String> {
            let (id, _) = intern_node(raw, nodes, order)?;
            record_node_membership(&id, subgraph_stack, node_membership);
            Ok(id)
        };
        let sources = node_group(left)
            .into_iter()
            .map(&mut intern)
            .collect::<Result<Vec<_>>>()?;
        for target in node_group(right) {
            let to = intern(target)?;
            for from in &sources {
                result.push(Edge {
                    from: from.clone(),
                    to: to.clone(),
                    label: label.clone(),
                    kind,
                    arrow,
                });
            }
        }
    }
    Ok(result)
}
fn extract_inline_label(segment: &str, prefix: &str) -> Option<(String, String)> {
    let trimmed = segment.trim_end();
    let Some(prefix_pos) = syntax_offsets(trimmed)
        .filter(|&i| trimmed[i..].starts_with(prefix))
        .last()
    else {
        return None;
    };

    let before = &trimmed[..prefix_pos];
    let after = &trimmed[prefix_pos + prefix.len()..];

    let mut after_chars = after.chars();
    match after_chars.next() {
        Some(ch) if ch.is_whitespace() => {
            let label = after.trim();
            let from = before.trim_end();
            if from.is_empty() || label.is_empty() {
                None
            } else {
                Some((from.to_string(), label.trim_matches('"').to_string()))
            }
        }
        _ => None,
    }
}

fn intern_node(
    raw: &str,
    nodes: &mut HashMap<String, Node>,
    order: &mut Vec<String>,
) -> Result<(String, bool)> {
    let spec = NodeSpec::parse(raw)?;
    Ok(insert_node_spec(spec, nodes, order))
}

fn insert_node_spec(
    spec: NodeSpec,
    nodes: &mut HashMap<String, Node>,
    order: &mut Vec<String>,
) -> (String, bool) {
    let NodeSpec { id, label, shape } = spec;
    let mut inserted = false;
    match nodes.entry(id.clone()) {
        Entry::Vacant(entry) => {
            let (width, height) = compute_node_dimensions(shape, &label);
            order.push(id.clone());
            entry.insert(Node {
                label,
                shape,
                image: None,
                width,
                height,
            });
            inserted = true;
        }
        Entry::Occupied(mut entry) => {
            let node = entry.get_mut();
            let is_placeholder = node.label == id
                && matches!(node.shape, NodeShape::Rectangle)
                && node.image.is_none()
                && (node.width - NODE_WIDTH).abs() < f32::EPSILON
                && (node.height - NODE_HEIGHT).abs() < f32::EPSILON;

            if is_placeholder {
                let (width, height) = compute_node_dimensions(shape, &label);
                node.label = label;
                node.shape = shape;
                node.width = width;
                node.height = height;
            }
        }
    }
    (id, inserted)
}

struct NodeSpec {
    id: String,
    label: String,
    shape: NodeShape,
}

impl NodeSpec {
    fn parse(raw: &str) -> Result<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            bail!("encountered empty node reference");
        }

        let mut id_end = trimmed.len();
        for (idx, ch) in trimmed.char_indices() {
            if matches!(ch, '[' | '(' | '{' | '>') {
                id_end = idx;
                break;
            }
        }

        let id = trimmed[..id_end].trim();
        if id.is_empty() {
            bail!("node identifier missing in segment '{trimmed}'");
        }

        let remainder = trimmed[id_end..].trim();
        let (label, shape) = if remainder.is_empty() {
            (id.to_string(), NodeShape::Rectangle)
        } else if let Some((label, shape)) = Self::parse_shape_spec(remainder) {
            (label, shape)
        } else {
            (trimmed.to_string(), NodeShape::Rectangle)
        };

        let label = label.trim_matches('"').to_string();
        Ok(NodeSpec {
            id: id.to_string(),
            label: if label.is_empty() {
                id.to_string()
            } else {
                label
            },
            shape,
        })
    }

    fn parse_shape_spec(spec: &str) -> Option<(String, NodeShape)> {
        let trimmed = spec.trim();
        if trimmed.is_empty() {
            return None;
        }

        if trimmed.starts_with("(((") && trimmed.ends_with(")))") && trimmed.len() >= 6 {
            let inner = trimmed[3..trimmed.len() - 3].trim();
            return Some((inner.to_string(), NodeShape::DoubleCircle));
        }

        if trimmed.starts_with("((") && trimmed.ends_with("))") && trimmed.len() >= 4 {
            let inner = trimmed[2..trimmed.len() - 2].trim();
            return Some((inner.to_string(), NodeShape::Circle));
        }

        if trimmed.starts_with("[[") && trimmed.ends_with("]]") && trimmed.len() >= 4 {
            let inner = trimmed[2..trimmed.len() - 2].trim();
            return Some((inner.to_string(), NodeShape::Subroutine));
        }

        if trimmed.starts_with("[(") && trimmed.ends_with(")]") && trimmed.len() >= 4 {
            let inner = trimmed[2..trimmed.len() - 2].trim();
            return Some((inner.to_string(), NodeShape::Cylinder));
        }

        if trimmed.starts_with("{{") && trimmed.ends_with("}}") && trimmed.len() >= 4 {
            let inner = trimmed[2..trimmed.len() - 2].trim();
            return Some((inner.to_string(), NodeShape::Hexagon));
        }

        if trimmed.starts_with("[/") && trimmed.ends_with("/]") && trimmed.len() >= 4 {
            let inner = trimmed[2..trimmed.len() - 2].trim();
            return Some((inner.to_string(), NodeShape::Parallelogram));
        }

        if trimmed.starts_with("[\\") && trimmed.ends_with("\\]") && trimmed.len() >= 4 {
            let inner = trimmed[2..trimmed.len() - 2].trim();
            return Some((inner.to_string(), NodeShape::ParallelogramAlt));
        }

        if trimmed.starts_with("[/") && trimmed.ends_with("\\]") && trimmed.len() >= 4 {
            let inner = trimmed[2..trimmed.len() - 2].trim();
            return Some((inner.to_string(), NodeShape::Trapezoid));
        }

        if trimmed.starts_with("[\\") && trimmed.ends_with("/]") && trimmed.len() >= 4 {
            let inner = trimmed[2..trimmed.len() - 2].trim();
            return Some((inner.to_string(), NodeShape::TrapezoidAlt));
        }

        if trimmed.starts_with('(') && trimmed.ends_with(')') && trimmed.len() >= 2 {
            let mut inner = trimmed[1..trimmed.len() - 1].trim().to_string();
            if inner.starts_with('[') && inner.ends_with(']') && inner.len() >= 2 {
                inner = inner[1..inner.len() - 1].trim().to_string();
            }
            return Some((inner, NodeShape::Stadium));
        }

        if trimmed.starts_with('[') && trimmed.ends_with(']') && trimmed.len() >= 2 {
            let inner = trimmed[1..trimmed.len() - 1].trim();
            return Some((inner.to_string(), NodeShape::Rectangle));
        }

        if trimmed.starts_with('{') && trimmed.ends_with('}') && trimmed.len() >= 2 {
            let inner = trimmed[1..trimmed.len() - 1].trim();
            return Some((inner.to_string(), NodeShape::Diamond));
        }

        if trimmed.starts_with('>') && trimmed.ends_with(']') && trimmed.len() >= 2 {
            let inner = trimmed[1..trimmed.len() - 1].trim();
            return Some((inner.to_string(), NodeShape::Asymmetric));
        }

        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_extended_shape_syntax() {
        let cases = [
            ("sub[[Subroutine]]", NodeShape::Subroutine, "Subroutine"),
            ("db[(Database)]", NodeShape::Cylinder, "Database"),
            ("hex{{Prep}}", NodeShape::Hexagon, "Prep"),
            ("stop(((Stop)))", NodeShape::DoubleCircle, "Stop"),
            ("lean[/Tilt/]", NodeShape::Parallelogram, "Tilt"),
            ("leanAlt[\\Lean\\]", NodeShape::ParallelogramAlt, "Lean"),
            ("prio[/Priority\\]", NodeShape::Trapezoid, "Priority"),
            ("manual[\\Manual/]", NodeShape::TrapezoidAlt, "Manual"),
            ("asym>Skewed]", NodeShape::Asymmetric, "Skewed"),
            ("term([Terminal])", NodeShape::Stadium, "Terminal"),
        ];

        for (input, expected_shape, expected_label) in cases {
            let spec = NodeSpec::parse(input).unwrap();
            assert_eq!(spec.shape, expected_shape, "shape mismatch for {input}");
            assert_eq!(spec.label, expected_label, "label mismatch for {input}");
        }
    }

    #[test]
    fn formats_extended_shapes() {
        let cases = [
            (NodeShape::Subroutine, "sub", "Task", "sub[[Task]]"),
            (NodeShape::Cylinder, "db", "Data", "db[(Data)]"),
            (NodeShape::Hexagon, "hex", "Prep", "hex{{Prep}}"),
            (NodeShape::DoubleCircle, "stop", "Stop", "stop(((Stop)))"),
            (NodeShape::Parallelogram, "lean", "Tilt", "lean[/Tilt/]"),
            (
                NodeShape::ParallelogramAlt,
                "leanAlt",
                "Tilt",
                "leanAlt[\\Tilt\\]",
            ),
            (
                NodeShape::Trapezoid,
                "prio",
                "Priority",
                "prio[/Priority\\]",
            ),
            (
                NodeShape::TrapezoidAlt,
                "manual",
                "Manual",
                "manual[\\Manual/]",
            ),
            (NodeShape::Asymmetric, "asym", "Skewed", "asym>Skewed]"),
        ];

        for (shape, id, label, expected) in cases {
            assert_eq!(
                shape.format_spec(id, label),
                expected,
                "format mismatch for {id}"
            );
        }
    }

    #[test]
    fn parses_inline_edge_labels() {
        let source = r#"
graph TD
    A -- Yes --> B;
    B --> C;
"#;

        let diagram = Diagram::parse(source).expect("diagram parse should succeed");
        assert_eq!(diagram.edges.len(), 2, "expected two edges");

        let yes_edge = diagram
            .edges
            .iter()
            .find(|edge| edge.label.as_deref() == Some("Yes"))
            .expect("expected inline labeled edge");
        assert_eq!(yes_edge.from, "A");
        assert_eq!(yes_edge.to, "B");
    }

    #[test]
    fn subgraph_direction_directive_does_not_become_a_node() {
        let source = r#"
graph LR
    subgraph s1["Chat agent"]
    direction LR
    A["user message"] --> B["wakes the model"]
    end
"#;

        let diagram = Diagram::parse(source).expect("diagram parse should succeed");
        assert_eq!(
            diagram.nodes.len(),
            2,
            "expected only the two declared nodes"
        );
        assert!(
            !diagram
                .nodes
                .values()
                .any(|node| node.label.eq_ignore_ascii_case("direction LR")),
            "the 'direction LR' directive must not be parsed as a node"
        );
    }

    #[test]
    fn parses_bidirectional_edges_and_quoted_labels() {
        let diagram = Diagram::parse("graph TD\nA[\"From\"] <-->|\"sync\"| B[\"To\"]")
            .expect("diagram parse should succeed");

        assert_eq!(diagram.nodes.len(), 2);
        assert_eq!(diagram.nodes["A"].label, "From");
        assert_eq!(diagram.nodes["B"].label, "To");
        assert_eq!(diagram.edges[0].arrow, EdgeArrowDirection::Both);
        assert_eq!(diagram.edges[0].label.as_deref(), Some("sync"));
    }

    #[test]
    fn parses_bidirectional_edge_variants() {
        for (line, kind, label) in [
            ("A <--> B", EdgeKind::Solid, None),
            ("A <-->|sync| B", EdgeKind::Solid, Some("sync")),
            ("A <-- sync --> B", EdgeKind::Solid, Some("sync")),
            ("A <-.-> B", EdgeKind::Dashed, None),
            ("A <-.->|sync| B", EdgeKind::Dashed, Some("sync")),
        ] {
            let diagram = Diagram::parse(&format!("graph TD\n{line}")).expect(line);
            assert_eq!(diagram.nodes.len(), 2, "{line}");
            let edge = &diagram.edges[0];
            assert_eq!((edge.from.as_str(), edge.to.as_str()), ("A", "B"), "{line}");
            assert_eq!(edge.arrow, EdgeArrowDirection::Both, "{line}");
            assert_eq!(edge.kind, kind, "{line}");
            assert_eq!(edge.label.as_deref(), label, "{line}");
        }
    }

    #[test]
    fn bidirectional_edges_survive_serialization() {
        for line in ["A <--> B", "A <-.-> B"] {
            let diagram = Diagram::parse(&format!("graph TD\n{line}")).unwrap();
            let reparsed = Diagram::parse(&diagram.to_definition()).unwrap();
            assert_eq!(reparsed.edges[0].arrow, EdgeArrowDirection::Both, "{line}");
            assert_eq!(reparsed.edges[0].kind, diagram.edges[0].kind, "{line}");
        }
    }

    #[test]
    fn resolves_forward_declared_nodes() {
        let source = r#"
graph TD
    F --> I;
    I(Official Node);
"#;

        let diagram = Diagram::parse(source).expect("diagram parse should succeed");
        let node = diagram
            .nodes
            .get("I")
            .expect("expected node I to be present");
        assert_eq!(node.label, "Official Node");
    }

    #[test]
    fn lays_out_polytrees_on_symmetric_columns() {
        let diagram = Diagram::parse(
            "graph TD\nA --> C\nB --> C\nC --> D\nD --> E\nD --> F\nD --> G\nE --> H\nF --> I\nG --> J",
        )
        .expect("diagram parse should succeed");
        let positions = diagram
            .layout(None)
            .expect("layout should succeed")
            .auto_positions;
        let close = |a: f32, b: f32| assert!((a - b).abs() < 0.01, "{a} != {b}");

        close(
            (positions["A"].x + positions["B"].x) / 2.0,
            positions["C"].x,
        );
        close(positions["C"].x, positions["D"].x);
        close(positions["D"].x, positions["F"].x);
        close(positions["E"].x, positions["H"].x);
        close(positions["F"].x, positions["I"].x);
        close(positions["G"].x, positions["J"].x);
    }

    #[test]
    fn preserves_recursive_tree_layout_inside_subgraphs() {
        let diagram = Diagram::parse(
            "graph TD\nX --> Y\nY --> Z\nX --> R\nsubgraph Cluster\nR --> A\nR --> B\nR --> C\nA --> D\nA --> E\nC --> F\nC --> G\nend\nZ --> G",
        )
        .expect("diagram parse should succeed");
        let positions = diagram
            .layout(None)
            .expect("layout should succeed")
            .auto_positions;
        let close = |a: f32, b: f32| assert!((a - b).abs() < 0.01, "{a} != {b}");

        close(positions["A"].y, positions["B"].y);
        close(positions["B"].y, positions["C"].y);
        close(positions["D"].y, positions["E"].y);
        close(positions["E"].y, positions["F"].y);
        close(positions["F"].y, positions["G"].y);
        close(
            (positions["A"].x + positions["C"].x) / 2.0,
            positions["R"].x,
        );
        close(
            (positions["D"].x + positions["E"].x) / 2.0,
            positions["A"].x,
        );
        close(
            (positions["F"].x + positions["G"].x) / 2.0,
            positions["C"].x,
        );
    }

    #[test]
    fn routes_backward_edges_around_separate_subgraphs() {
        let diagram = Diagram::parse(
            "graph TD\nsubgraph Upper\nA --> B\nend\nsubgraph Lower\nC --> D\nend\nC --> B",
        )
        .expect("diagram parse should succeed");
        let positions = HashMap::from([
            ("A".into(), Point { x: 0.0, y: 0.0 }),
            ("B".into(), Point { x: 0.0, y: 160.0 }),
            ("C".into(), Point { x: 200.0, y: 480.0 }),
            ("D".into(), Point { x: 200.0, y: 640.0 }),
        ]);
        let routes = diagram
            .compute_routes(&positions, None)
            .expect("routing should succeed");
        let edge = diagram
            .edges
            .iter()
            .find(|edge| edge.from == "C" && edge.to == "B")
            .unwrap();
        let route = &routes[&edge_identifier(edge)];
        let frames: Vec<_> = diagram
            .subgraphs
            .iter()
            .filter_map(|subgraph| {
                group_bounds(&subgraph_nodes(subgraph), &positions, &diagram.nodes)
                    .map(padded_group_bounds)
            })
            .collect();
        let min_x = frames
            .iter()
            .map(|frame| frame.min_x)
            .fold(f32::MAX, f32::min);
        let max_x = frames
            .iter()
            .map(|frame| frame.max_x)
            .fold(f32::MIN, f32::max);

        assert!(route.iter().any(|point| point.x < min_x || point.x > max_x));
    }

    #[test]
    fn flowchart_keyword_is_accepted_like_graph() {
        let diagram = Diagram::parse("flowchart LR\nA --> B").unwrap();
        assert!(matches!(diagram.direction, Direction::LeftRight));
        assert_eq!(diagram.edges.len(), 1);
    }

    fn parsed_ids_of(diagram: &Diagram) -> Vec<String> {
        let mut ids: Vec<_> = diagram.nodes.keys().cloned().collect();
        ids.sort();
        ids
    }

    fn parsed_ids(source: &str) -> Vec<String> {
        parsed_ids_of(&Diagram::parse(source).unwrap())
    }

    #[test]
    fn node_ids_starting_with_subgraph_are_not_subgraph_headers() {
        assert_eq!(
            parsed_ids("graph TD\nsubgraphs --> subgraph1"),
            vec!["subgraph1", "subgraphs"]
        );
    }

    #[test]
    fn styling_statements_do_not_become_nodes() {
        let source = "graph TD\nA --> B\nclassDef hot fill:#f00\nclass A hot\nstyle B fill:#0f0\nlinkStyle 0 stroke:red\nclick A callback";
        assert_eq!(parsed_ids(source), vec!["A", "B"]);
    }

    #[test]
    fn semicolons_separate_statements_on_one_line() {
        let diagram = Diagram::parse("graph TD\nA --> B; B --> C").unwrap();
        assert_eq!(
            parsed_ids("graph TD\nA --> B; B --> C"),
            vec!["A", "B", "C"]
        );
        assert_eq!(diagram.edges.len(), 2);
    }

    fn edge_pairs(diagram: &Diagram) -> Vec<(String, String)> {
        let mut pairs: Vec<_> = diagram
            .edges
            .iter()
            .map(|edge| (edge.from.clone(), edge.to.clone()))
            .collect();
        pairs.sort();
        pairs
    }

    fn pairs(expected: &[(&str, &str)]) -> Vec<(String, String)> {
        let mut pairs: Vec<_> = expected
            .iter()
            .map(|(from, to)| (from.to_string(), to.to_string()))
            .collect();
        pairs.sort();
        pairs
    }

    #[test]
    fn realistic_flowchart_header_diagram_parses() {
        let diagram = Diagram::parse(
            "flowchart LR
    client[Client] --> api[API gateway]
    api --> auth{Authenticated?}
    auth -->|yes| svc[Orders service]
    auth -->|no| deny[401 response]
    svc --> db[(Orders DB)]
",
        )
        .unwrap();
        assert!(matches!(diagram.direction, Direction::LeftRight));
        assert_eq!(
            parsed_ids_of(&diagram),
            ["api", "auth", "client", "db", "deny", "svc"]
        );
        assert_eq!(
            edge_pairs(&diagram),
            pairs(&[
                ("client", "api"),
                ("api", "auth"),
                ("auth", "svc"),
                ("auth", "deny"),
                ("svc", "db")
            ])
        );
    }

    #[test]
    fn realistic_diagram_with_subgraph_prefixed_ids_parses() {
        let diagram = Diagram::parse(
            "graph TD
    subgraph pipeline[\"Build pipeline\"]
        lint --> test
        test --> package
    end
    subgraph_cache[(Build cache)] --> lint
    package --> subgraphs_registry[Artifact registry]
",
        )
        .unwrap();
        assert_eq!(
            parsed_ids_of(&diagram),
            [
                "lint",
                "package",
                "subgraph_cache",
                "subgraphs_registry",
                "test"
            ]
        );
        assert_eq!(diagram.subgraphs.len(), 1);
        assert_eq!(diagram.subgraphs[0].label, "Build pipeline");
        assert_eq!(
            edge_pairs(&diagram),
            pairs(&[
                ("lint", "test"),
                ("test", "package"),
                ("subgraph_cache", "lint"),
                ("package", "subgraphs_registry")
            ])
        );
    }

    #[test]
    fn realistic_diagram_with_styling_block_only_has_real_nodes() {
        let diagram = Diagram::parse(
            "graph LR
    A[Commit] --> B[CI]
    B --> C{Green?}
    C -->|yes| D[Deploy]
    C -->|no| E[Notify author]

    classDef good fill:#d4f8d4,stroke:#2d3748
    classDef bad fill:#f8d4d4,stroke:#2d3748
    class D good
    class E bad
    style A fill:#fff7cc
    linkStyle 0 stroke:#2d3748
    click D \"https://example.com/deploys\"
",
        )
        .unwrap();
        assert_eq!(parsed_ids_of(&diagram), ["A", "B", "C", "D", "E"]);
        assert_eq!(diagram.edges.len(), 4);
    }

    #[test]
    fn realistic_diagram_with_semicolon_separated_statements_parses() {
        let diagram = Diagram::parse(
            "graph LR
    A[Request] --> B[Validate]; B --> C[Process]; C --> D[Respond]
    B --> E[Reject]; E --> D
",
        )
        .unwrap();
        assert_eq!(parsed_ids_of(&diagram), ["A", "B", "C", "D", "E"]);
        assert_eq!(
            edge_pairs(&diagram),
            pairs(&[("A", "B"), ("B", "C"), ("C", "D"), ("B", "E"), ("E", "D")])
        );
        assert_eq!(diagram.nodes["B"].label, "Validate");
    }
}

#[test]
fn gantt_forward_references_and_directive_boundaries() {
    let d=Diagram::parse("gantt\nsectional review :r, after build, until ship\nBuild :build, 2026-01-01, 1d\nShip :ship, 2026-01-09, 1d").unwrap();
    let DiagramKind::Gantt(g) = d.kind else {
        panic!()
    };
    assert_eq!(g.tasks[0].start_day, g.tasks[1].end_day);
    assert_eq!(g.tasks[0].end_day - g.tasks[0].start_day, 7.);
    for bad in [
        "A :2026-02-30, 1d",
        "A :after missing, 1d",
        "A :a, after b, 1d\nB :b, after a, 1d",
    ] {
        assert!(Diagram::parse(&format!("gantt\n{bad}")).is_err());
    }
}

#[test]
fn gantt_dates_round_trip() {
    for (fmt, text) in [
        ("HH:mm:ss", "09:15:42"),
        ("ss", "30"),
        ("X", "1704067200"),
        ("x", "1704067200000"),
        ("YYYY-MM-DD", "2024-02-29"),
    ] {
        assert_eq!(
            format_gantt_day(parse_gantt_datetime(text, fmt).unwrap(), fmt),
            text
        );
    }
    assert_eq!(
        parse_gantt_datetime("1704067200", "X"),
        parse_yyyy_mm_dd("2024-01-01")
    );
}
