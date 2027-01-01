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
fn malformed_image_keeps_the_graph() {
    let graph =
        oxdraw::Diagram::parse("graph TD\nA --> B\n%% OXDRAW IMAGE A image/png !!!").unwrap();
    assert_eq!(graph.edges.len(), 1);
    assert!(graph.nodes["A"].image.is_none());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn stdin_honors_embedded_layout() {
    let source = "graph TD\nA --> B\n%% OXDRAW LAYOUT START\n%% {\"nodes\":{\"A\":{\"x\":300,\"y\":100}}}\n%% OXDRAW LAYOUT END\n";
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("diagram.mmd");
    std::fs::write(&file, source).unwrap();
    let render = |input: &str| {
        let output = dir.path().join("output.svg");
        assert_cmd::cargo::cargo_bin_cmd!("oxdraw")
            .args(["--input", input, "--output"])
            .arg(&output)
            .write_stdin(source)
            .assert()
            .success();
        std::fs::read_to_string(output).unwrap()
    };
    assert_eq!(render("-"), render(file.to_str().unwrap()));
}
