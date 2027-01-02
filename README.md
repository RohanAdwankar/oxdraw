# oxdraw

![Adding nodes, changing their shapes, and dragging them around the Oxdraw canvas](docs/editor-demo.gif)

[Try the editor](https://rohanadwankar.github.io/oxdraw/)

## Overview

The goal of `oxdraw` is to make it easy to create and maintain high-quality diagrams using a declarative and reproducible syntax.
Charts are written in [Mermaid](https://mermaid.js.org/) syntax, while a web interface allows users to fine-tune positions, connector paths, colors, and other styling components. Whenever a diagram is tweaked visually, the structural changes are persisted back to the source file as declarative code so that everything remains deterministic and versionable.
Aside from the normal diagrams, oxdraw can also embed images directly into the diagrams and view codemaps of codebase where nodes are linked to codesegments.
The changes are saved as comments in the mermaid file so it remains compatible with other Mermaid tools.
The repo is composed of the Rust CLI to compile `.mmd` files into images, a React based web interface to editing the files, and some AI and static analysis algorithm options for automatic generation of code maps.

Feel free to try it out [here](https://rohanadwankar.github.io/oxdraw/). Since the algorithm in rust is compiled to wasm it can be deployed easily as a static site.

## Vision

The reason I started this project was I used Mermaid a lot in the past when making architecture diagrams or trying to understand large codebases through having AI tools generate .mmd files to visualize them. However what typically happened was since these diagrams couldn't be edited minutely for example cleaning up joints and chart organization, I would have to move over the diagrams I started to things like Lucidchart. So the big picture goal of this project is to unite the benefits of code generated diagramming like Mermaid with the customizability of diagram software like Lucidchart.

## Usage

### Install from Cargo

```bash
cargo install oxdraw
```

### Render a Diagram from a File

```bash
oxdraw --input flow.mmd  
```

### Launch the Interactive Editor

```bash
oxdraw --input flow.mmd --edit
```

For flowcharts, the editor matches node colors to the light or dark theme. Turn on **Properties → Pastel nodes** to restore the original colors. The editor remembers this preference in your browser. Switching palettes leaves your Mermaid source and custom node colors intact.

### Sharing

To share your diagrams there are currently 2 options: 
1. Export as an Image (png or svg).
2. Share button on the [static site](https://rohanadwankar.github.io/oxdraw/)) which saves your diagram in the hash fragment of the URL so your coworkers can view and perhaps make edits to the diagram you created.

### Gantt Syntax
Aside from the default flowcharts, Gantt charts can also be rendered in Mermaid syntax using the CLI.

They also can be easily modified in the web editor using the `--edit` flag which syncs the changes to the file.

https://github.com/user-attachments/assets/8cd00ec4-8687-4520-9c5d-629e4d28aedc

### Have AI Generate a Codemap
This will also launch the interactive viewer mapping the nodes to files in the repo. You can refer to [ai.md](docs/ai.md) for free resources on setting up AI access

```bash
oxdraw --code-map ./ --gemini YOUR_API_KEY
# or if you don't have AI access set up, you can use this simple static analysis based code map generator to get an idea of the feature:
oxdraw --code-map ./src/diagram.rs --no-ai --output test.png
```

### Have AI Generate a Codedown (Markdown + Code Mappings)

https://github.com/user-attachments/assets/da77a7d0-9c22-4e48-ad8b-b7f29213ba45

"Codedowns" are Markdown documents that include embedded mapping metadata so the editor can make headings/paragraphs/inline code clickable and jump into the codebase. 
Aside from the explicit mappings, oxdraw will automatically map inline codeblocks to their definitions in the codebase or filenames to the relevant file.

`--codedown-style` selects a built-in prompt preset (architecture/tutorial/api). You can further refine the output by appending extra instructions via `--prompt`.

```bash
# Generate a codedown from a repo and launch the viewer
oxdraw --codedown ./ --gemini YOUR_API_KEY

# Same, but with extra instructions appended to a preset prompt
oxdraw --codedown ./ --codedown-style architecture --gemini YOUR_API_KEY --prompt "Focus on auth + request lifecycle"

# Save the codedown to a file instead of launching the viewer
oxdraw --codedown ./ --codedown-style api --gemini YOUR_API_KEY --output docs/architecture.md

# Print the codedown to stdout
oxdraw --codedown ./ --gemini YOUR_API_KEY --output -
```

### Augment an Existing Markdown File With Code Mappings

If you already have a markdown doc (e.g. `docs/notes.md`) and want to add mappings so it becomes clickable in the viewer:

```bash
# Produces docs/notes-mapped.md by default
oxdraw --augment-markdown docs/notes.md --repo-path . --gemini YOUR_API_KEY

# Or explicitly write to a file
oxdraw --augment-markdown docs/notes.md --repo-path . --gemini YOUR_API_KEY --output docs/notes.codedown.md
```

### View a Codedown

If you pass a `.md` file via `--input` and it contains codedown mappings, `oxdraw` will open it in the codedown viewer.

```bash
oxdraw --input docs/architecture.md
```

## Features

### Automatic node icons

Rectangles and stadiums get a small line icon when their label contains a recognized engineering term and there is room beside the text. For example, `Client` gets a monitor, `Postgres` a database, and `Show error` a warning triangle. Explicit images take priority.

Matching is local and case-insensitive. Punctuation separates words, so `API-Gateway` matches `API Gateway`. Longer phrases win, then the first matching group in [the icon list](src/icons.rs). These are best-effort hints. They leave the Mermaid source and layout unchanged.

### CLI Flags

| Flag | Description |
| --- | --- |
| `-i, --input <PATH>` | Read a Mermaid source file; pass `-` to consume stdin instead. |
| `-o, --output <PATH>` | Write the rendered asset to a specific path; pass `-` to stream SVG to stdout. Defaults to `<input>.svg` (or `<input>.<format>` if an explicit format is chosen) and `out.svg` when reading from stdin. |
| `--png` | Shorthand for `--output-format png` |
| `--scale <FACTOR>` | Scale multiplier for PNG rasterization (default `10.0`); values must be greater than zero. Ignored for SVG output. |
| `--margin <PIXELS>` | Empty space around the diagram (default `80`). Flowcharts only, and ignored by `--code-map`. |
| `--edit` | Launch the interactive editor pointing at the supplied diagram instead of emitting an asset once. |
| `--serve-host <ADDR>` | Override the bind address used while `--edit` is active (default `127.0.0.1`). |
| `--serve-port <PORT>` | Override the HTTP port while `--edit` is active (default `5151`). |
| `-b, --background-color <COLOR>` | Background fill passed to the renderer (currently SVG only). Applies to both one-off renders and the editor preview. |
| `-q, --quiet` | Suppress informational stdout such as the success message after rendering to disk. |
| `-n, --new` | Create new mermaid file and serves for editing. |
| `--code-map <PATH>` | Generate a code map from the given codebase path. |
| `--codedown <PATH>` | Generate a codedown (markdown with code mappings) from the given codebase path (launches viewer unless `--output` is set). |
| `--codedown-style <STYLE>` | Documentation style for codedown generation: `architecture`, `tutorial`, or `api` (requires `--codedown`). |
| `--augment-markdown <PATH>` | Augment an existing markdown file with code mappings (writes to `--output` or defaults to `<stem>-mapped.md`). |
| `--repo-path <PATH>` | Repository path used by `--augment-markdown` (defaults to current directory). |
| `--api-key <KEY>` | API Key for the LLM (optional, defaults to environment variable if not set). |
| `--model <MODEL>` | Model to use for AI-backed generation (codemap/codedown/augment-markdown). |
| `--api-url <URL>` | API URL for the LLM. |
| `--regen` | Force regeneration even if a cache exists (codemap/codedown). |
| `--prompt <PROMPT>` | Extra instructions appended to the AI prompt (codemap/codedown). |
| `--no-ai` | Use deterministic generation instead of AI (only for `--code-map`). |
| `--max-nodes <N>` | Maximum number of nodes to generate in deterministic mode (default `20`). |
| `--gemini <KEY>` | Use Google Gemini API with the provided key (conflicts with `--api-key`). |

### Frontend Features

| Control | What it does |
| --- | --- |
| `Delete selected` | Removes the currently selected node or edge; available via the Delete/Backspace keys as well. |
| Node Fill/Stroke/Text pickers | Apply per-node color overrides; double-clicking a node clears its override. |
| `Reset node style` | Remove all color overrides for the selected node. |
| Edge Color picker | Override the selected edge stroke color. |
| Edge Line selector | Toggle between solid and dashed stroke styles. |
| Edge Arrow selector | Choose arrow directions (forward/backward/both/none). |
| `Add control point` | Insert a new draggable waypoint on the selected edge to fine-tune routing. |
| `Reset edge style` | Drop edge-specific styling and revert to defaults; double-clicking an edge handle also clears its manual path. |

**Canvas and editor interactions**

- Drag nodes to update their stored positions with grid snapping and live alignment guides; Shift+Arrow nudges the selection in grid-sized jumps.
- Drag edge handles (or the label handle) to reshape routes; double-click an edge to insert a handle and double-click a handle to remove overrides.
- Drag an entire subgraph container to move all of its member nodes (and any edge overrides) together while maintaining separation from sibling groups.
- The source panel mirrors the Mermaid file, auto-saves after short idle periods, and surfaces pending/saving/error states alongside the current selection.
- Status text in the top toolbar signals loading, saving, and the currently edited file path.

### The Diagram Algorithm

https://github.com/user-attachments/assets/4430147a-83d8-4d83-aca6-7beec197c0e3

The path drawing algorithm is fun because there is a lot of ambiguity with what optimal behavior could be.
Some prefer smooth lines because there is less total line but I prefer strong edges to make the diagram a bit more clear. 
Some prefer no overlapping lines but I sometimes prefer an overlap rather than letting the lines get super long and string out of the diagram very far.
Some prefer less overall joints which is directly contrary to some people's preferences for orthogonal lines.
This is an example of using the delete key to remove one relationship and then using the arrow keys to move around one the nodes and seeing how the algorithm recomputes the positioning.
There's definitely some improvements to be made to this algorithm so I imagine this will keep getting better and eventually add variants for different preferences :)

## Community
If you do end up using oxdraw or are interested in contributing to oxdraw feel free to send me a message in the oxdraw channel on [my discord](https://discord.gg/cHpnNAYqD3), open a Github Issue, or submite a PR. I would love to hear how you are using it, any feedback you have, and/or add your project to this section! 

Check out these projects involving oxdraw:
- [Typst-Oxdraw](https://github.com/hongjr03/typst-oxdraw/) is a repo that integrates oxdraw diagrams into Typst documents. 
- [Asciidoctor](https://docs.asciidoctor.org/diagram-extension/latest/diagram_types/oxdraw/) has oxdraw support. 
- [oxmap](https://github.com/RohanAdwankar/oxmap) is a TUI which generates .mmd file flowcharts and uses Oxdraw as a library for the path drawing algorithm. 
