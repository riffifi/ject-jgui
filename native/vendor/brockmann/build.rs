use lyon_tessellation::{BuffersBuilder, FillOptions, FillTessellator, FillVertex, VertexBuffers, LineCap, LineJoin, StrokeOptions, StrokeTessellator, StrokeVertex};
use std::{env, fs, path::PathBuf};
fn main() {
    let names = [
        "dots-three",
        "dots-three-vertical",
        "plus",
        "minus",
        "x",
        "check",
        "caret-up",
        "caret-down",
        "caret-left",
        "caret-right",
        "arrow-up",
        "arrow-down",
        "arrow-left",
        "arrow-right",
        "play",
        "stop",
        "record",
    ];
    let mut output = String::from("pub static MESHES: &[(&[[f32;2]], &[u16])] = &[\n");
    for suffix in ["", "-bold"] {
        for name in names {
            let path = format!("assets/icons/{name}{suffix}.svg");
            println!("cargo:rerun-if-changed={path}");
            let source = fs::read_to_string(path).unwrap();
            let doc = roxmltree::Document::parse(&source).unwrap();
            let mut mesh: VertexBuffers<[f32; 2], u16> = VertexBuffers::new();
            for node in doc.descendants().filter(|n| n.has_tag_name("path")) {
                let path = lyon_svg::path_utils::build_path(
                    lyon_svg::path::Path::builder().with_svg(),
                    node.attribute("d").unwrap(),
                )
                .unwrap();
                FillTessellator::new()
                    .tessellate_path(
                        &path,
                        &FillOptions::default().with_tolerance(0.08),
                        &mut BuffersBuilder::new(&mut mesh, |v: FillVertex| {
                            v.position().to_array()
                        }),
                    )
                    .unwrap();
            }
            output.push_str(&format!("(&{:?}, &{:?}),\n", mesh.vertices, mesh.indices));
        }
    }
    output.push_str("];\n");
    write_lucide_meshes(&mut output);
    fs::write(
        PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("icons.rs"),
        output,
    )
    .unwrap();
}

// Read the closed, checked-in Lucide subset. No runtime SVG loading.
fn write_lucide_meshes(output: &mut String) {
    output.push_str("pub static TOOLBAR_ICONS: &[(&str, &[[f32;2]], &[u16])] = &[\n");
    for name in ["file-plus", "folder-open", "save", "play", "square", "search", "hash", "terminal", "x", "check", "panel-bottom"] {
        let file = format!("assets/lucide/{name}.svg");
        println!("cargo:rerun-if-changed={file}");
        let source = fs::read_to_string(&file).unwrap();
        let doc = roxmltree::Document::parse(&source).unwrap();
        let root = doc.root_element();
        assert_eq!(root.attribute("viewBox"), Some("0 0 24 24"));
        let mut mesh: VertexBuffers<[f32; 2], u16> = VertexBuffers::new();
        let mut stroke = StrokeTessellator::new();
        let options = StrokeOptions::default().with_line_width(2.).with_tolerance(0.06)
            .with_line_cap(LineCap::Round).with_line_join(LineJoin::Round);
        for node in root.children().filter(|n| n.is_element()) {
            let number = |name| -> f32 { node.attribute(name).unwrap().parse().unwrap() };
            let data = match node.tag_name().name() {
                "path" => node.attribute("d").unwrap().to_owned(),
                "line" => format!("M{} {}L{} {}", number("x1"), number("y1"), number("x2"), number("y2")),
                "polyline" => format!("M{}", node.attribute("points").unwrap()),
                "circle" => {
                    let (x, y, r) = (number("cx"), number("cy"), number("r"));
                    format!("M{} {y} A{r} {r} 0 1 1 {} {y} A{r} {r} 0 1 1 {} {y}Z", x-r, x+r, x-r)
                }
                "rect" => {
                    let (x, y, w, h) = (number("x"), number("y"), number("width"), number("height"));
                    let r = node.attribute("rx").map(|_| number("rx")).unwrap_or(0.);
                    let (right, end) = (x + w, y + h);
                    format!("M{} {y} H{} Q{right} {y} {right} {} V{} Q{right} {end} {} {end} H{} Q{x} {end} {x} {} V{} Q{x} {y} {} {y}Z",
                        x+r, right-r, y+r, end-r, right-r, x+r, end-r, y+r, x+r)
                }
                other => panic!("unsupported Lucide shape: {other} ({file})"),
            };
            let path = lyon_svg::path_utils::build_path(lyon_svg::path::Path::builder().with_svg(), &data).unwrap();
            stroke.tessellate_path(&path, &options, &mut BuffersBuilder::new(&mut mesh, |v: StrokeVertex| v.position().to_array())).unwrap();
        }
        assert!(!mesh.indices.is_empty(), "empty Lucide icon: {name}");
        output.push_str(&format!("({name:?}, &{:?}, &{:?}),\n", mesh.vertices, mesh.indices));
    }
    output.push_str("];\n");
}
