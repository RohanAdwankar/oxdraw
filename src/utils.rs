use crate::{LAYOUT_BLOCK_END, LAYOUT_BLOCK_START};
use anyhow::Context;

pub fn escape_xml(input: &str) -> String {
    let mut escaped = String::new();
    for ch in input.chars() {
        match ch {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&apos;"),
            other => escaped.push(other),
        }
    }
    escaped
}

pub fn split_source_and_overrides(
    source: &str,
) -> anyhow::Result<(String, crate::LayoutOverrides)> {
    let mut definition_lines = Vec::new();
    let mut layout_lines = Vec::new();
    let mut in_block = false;
    let mut found_block = false;

    for line in source.lines() {
        let trimmed = line.trim();
        if trimmed.eq_ignore_ascii_case(LAYOUT_BLOCK_START) {
            if in_block {
                anyhow::bail!("nested '{}' sections are not supported", LAYOUT_BLOCK_START);
            }
            in_block = true;
            found_block = true;
            continue;
        }
        if trimmed.eq_ignore_ascii_case(LAYOUT_BLOCK_END) {
            if !in_block {
                anyhow::bail!(
                    "encountered '{}' without a matching start",
                    LAYOUT_BLOCK_END
                );
            }
            in_block = false;
            continue;
        }

        if in_block {
            if trimmed.is_empty() {
                continue;
            }
            let mut segment = line.trim_start();
            if let Some(rest) = segment.strip_prefix("%%") {
                segment = rest.trim_start();
            }
            layout_lines.push(segment.to_string());
        } else {
            definition_lines.push(line);
        }
    }

    if in_block {
        anyhow::bail!(
            "layout metadata block was not terminated with '{}'",
            LAYOUT_BLOCK_END
        );
    }

    let mut definition = definition_lines.join("\n");
    if source.ends_with('\n') {
        definition.push('\n');
    }

    let mut overrides: crate::LayoutOverrides = if found_block {
        let json = layout_lines.join("\n");
        if json.trim().is_empty() {
            crate::LayoutOverrides::default()
        } else {
            serde_json::from_str(&json)
                .with_context(|| "failed to parse embedded oxdraw layout block")?
        }
    } else {
        crate::LayoutOverrides::default()
    };

    // Older files keyed every parallel route/style by connector alone.
    // Carry that shared setting to each labeled edge unless already customized.
    if (!overrides.edges.is_empty() || !overrides.edge_styles.is_empty())
        && let Ok(diagram) = crate::Diagram::parse(&definition)
    {
        let mut legacy = std::collections::HashSet::new();
        let mut live = std::collections::HashSet::new();
        for edge in &diagram.edges {
            let old = crate::diagram::legacy_edge_identifier(edge);
            let id = crate::edge_identifier(edge);
            live.insert(id.clone());
            if old == id {
                continue;
            }
            if let Some(points) = overrides.edges.get(&old).cloned() {
                overrides.edges.entry(id.clone()).or_insert(points);
            }
            if let Some(style) = overrides.edge_styles.get(&old).cloned() {
                overrides.edge_styles.entry(id).or_insert(style);
            }
            legacy.insert(old);
        }
        for key in legacy.difference(&live) {
            overrides.edges.remove(key);
            overrides.edge_styles.remove(key);
        }
    }
    Ok((definition, overrides))
}
