use anyhow::Result;
use oxdraw::Diagram;

#[test]
fn diagram_parse_and_render_svg() -> Result<()> {
    let definition = r#"
        graph TD
            A[Start] -->|process| B[End]
    "#;

    let diagram = Diagram::parse(definition)?;
    let svg = diagram.render_svg("white", None)?;

    assert!(
        svg.contains("<svg"),
        "rendered svg should contain root element"
    );
    assert!(svg.contains("Start"), "node labels should appear in output");

    Ok(())
}

#[test]
fn diagram_render_png_has_png_header() -> Result<()> {
    let definition = r#"
        graph LR
            Start --> Finish
    "#;

    let diagram = Diagram::parse(definition)?;
    let png = diagram.render_png("white", None, 2.0)?;

    const PNG_MAGIC: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    assert!(
        png.starts_with(PNG_MAGIC),
        "rendered png should start with PNG header"
    );

    Ok(())
}

#[test]
fn diagram_parses_image_comments() -> Result<()> {
    let definition = include_str!("input/image_node.mmd");
    let diagram = Diagram::parse(definition)?;

    let (node_id, node) = diagram
        .nodes
        .iter()
        .find(|(_, node)| node.image.is_some())
        .expect("expected an image node to be present");
    let image = node
        .image
        .as_ref()
        .expect("expected node image to be parsed");

    assert_eq!(image.mime_type, "image/png");
    assert!(!image.data.is_empty(), "image payload should not be empty");

    let svg = diagram.render_svg("white", None)?;
    assert!(
        svg.contains(&format!("clip-path=\"url(#oxdraw-node-clip-{})\"", node_id)),
        "rendered svg should reference the node clip path"
    );
    assert!(
        svg.contains("data:image/png;base64,"),
        "rendered svg should contain a data URI for the embedded image"
    );

    Ok(())
}

#[test]
fn margin_changes_the_canvas_size() -> Result<()> {
    fn canvas_size(svg: &str) -> (f32, f32) {
        let attribute = |name: &str| {
            let start = svg.find(name).expect("attribute") + name.len();
            let end = start + svg[start..].find('"').expect("closing quote");
            svg[start..end].parse::<f32>().expect("number")
        };
        (attribute("width=\""), attribute("height=\""))
    }

    let diagram = Diagram::parse("graph TD\n    A --> B")?;
    let (default_width, default_height) = canvas_size(&diagram.render_svg("white", None)?);

    let (width, height) = canvas_size(&diagram.render_svg_with_margin("white", None, 8.0)?);

    // 72px less on each side
    assert_eq!(default_width - width, 144.0);
    assert_eq!(default_height - height, 144.0);

    Ok(())
}

#[test]
fn zero_margin_does_not_clip_strokes() -> Result<()> {
    fn painted_pixels(diagram: &Diagram, margin: f32) -> Result<usize> {
        let png = diagram.render_png_with_margin("white", None, 1.0, margin)?;
        let pixmap = tiny_skia::Pixmap::decode_png(&png)?;
        Ok(pixmap
            .pixels()
            .iter()
            .filter(|pixel| (pixel.red(), pixel.green(), pixel.blue()) != (255, 255, 255))
            .count())
    }

    for definition in [
        "graph TD\n    A[Node]",
        "graph TD\n    A(Node)",
        "graph TD\n    A((Node))",
        "graph TD\n    A(((Node)))",
        "graph TD\n    A{Node}",
        "graph TD\n    A[[Node]]",
        "graph TD\n    A[(Node)]",
        "graph TD\n    A{{Node}}",
        "graph TD\n    A[/Node/]",
        "graph TD\n    A[\\Node\\]",
        "graph TD\n    A[/Node\\]",
        "graph TD\n    A[\\Node/]",
        "graph TD\n    A>Node]",
        "graph TD\n    A[A label with a fractional width]",
        "graph LR\n    A ==> B\n    B ==> A",
        "graph TD\n    subgraph S\n    A --> B\n    end",
    ] {
        let diagram = Diagram::parse(definition)?;
        assert_eq!(
            painted_pixels(&diagram, 0.0)?,
            painted_pixels(&diagram, 20.0)?,
            "{definition}"
        );
    }

    Ok(())
}

#[test]
fn margin_must_give_a_valid_canvas() -> Result<()> {
    let diagram = Diagram::parse("graph TD\n    A --> B")?;

    for margin in [-1.0, f32::NAN, f32::INFINITY, 2e38] {
        assert!(
            diagram
                .render_svg_with_margin("white", None, margin)
                .is_err()
        );
    }

    Ok(())
}
