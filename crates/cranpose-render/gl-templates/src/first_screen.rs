//! The exact GLSL of the WebGL stages a page's first screen compiles, which
//! the page fetches beside its wasm as it starts, so the browser compiles
//! and links each first screen program from the stage's own GLSL instead of
//! its template (see [`crate::exact`]).
//!
//! The file is UTF-8 text made of fields, each its length in bytes in
//! decimal, a colon, then its bytes. Its first field is
//! `cranpose-first-screen-glsl/4/` and the key of the framework shaders it
//! was written from (`cranpose_ui_graphics::framework_shaders::SOURCES_KEY`),
//! its second the `id` of the canvas the page drew to, empty where the page
//! named none or the runs named several.
//!
//! Then come the programs of the framework: their number, then for each one its
//! line, `MODULE|VERTEX|FRAGMENT|NAME=VALUE,...`, then the sizes of the canvases whose first screen draws with it,
//! `WIDTHxHEIGHT` in logical pixels apart by spaces, empty for one that the page
//! builds later, then its vertex stage and its fragment stage,
//! each as: the GLSL;
//! the number of blocks, then each block's name, `1` for storage or `0`,
//! group and binding; the number of textures, then each texture's name,
//! storage, group, binding, `1` and the sampler's group and binding or `0`
//! for no sampler; the number of varyings, then each one's name and
//! location; and the number of clip distances.
//!
//! The programs of the app's own shaders end the file: their number, then for
//! each one the sizes of the canvases whose first screen draws with it, its
//! vertex GLSL and its fragment GLSL. The page's script links them ahead of the
//! app, hands them over by their text and cuts them off the file that the app
//! reads.

use std::collections::{BTreeMap, BTreeSet};

use naga::{Module, back::PipelineConstants, valid};

use crate::Generated;

/// The file of the exact GLSL of each stage listed in `stages`, one line a
/// program of a run: `WIDTHxHEIGHT|CANVAS|MODULE|VERTEX|FRAGMENT|NAME=VALUE,...`,
/// the size in logical pixels and the `id` of the canvas the run drew to, the name of
/// a module of `modules`, its entry points and the pipeline's constants. The
/// size is empty for a program that the run's first screen did not draw with.
/// A program of the app's own shader has the line `GLSL`, its vertex
/// GLSL and its fragment GLSL, apart by tabs, in the place of the module and all
/// after it, with a vertical tab for each end of a line.
/// `sources_key` is the key of the shaders `modules` holds: a page whose
/// shaders differ refuses the file.
pub fn first_screen_glsl(
    modules: &[(&str, &str)],
    sources_key: u64,
    stages: &str,
) -> Result<String, String> {
    let Listed {
        framework,
        own,
        canvases,
    } = Listed::read(stages)?;
    let canvas = match canvases.first() {
        Some(canvas) if canvases.len() == 1 => canvas,
        _ => "",
    };
    let mut parsed: BTreeMap<&str, (Module, valid::ModuleInfo)> = BTreeMap::new();
    let mut file = Fields::default();
    file.text(&format!("cranpose-first-screen-glsl/4/{sources_key}"));
    file.text(canvas);
    file.number(framework.len());
    for (line, sizes) in framework {
        let [name, vertex, fragment, constants] = line.split('|').collect::<Vec<_>>()[..] else {
            return Err(format!("not a stage line: {line}"));
        };
        if !parsed.contains_key(name) {
            let (_, source) = modules
                .iter()
                .find(|(module, _)| *module == name)
                .ok_or_else(|| format!("no shader module {name}"))?;
            let module = naga::front::wgsl::parse_str(source)
                .map_err(|error| error.emit_to_string(source))?;
            let info = crate::generate::validate(&module)?;
            parsed.insert(name, (module, info));
        }
        let (module, info) = &parsed[name];
        let values = pipeline_constants(constants)?;
        file.text(line);
        file.sizes(sizes);
        for (entry, stage) in [
            (vertex, naga::ShaderStage::Vertex),
            (fragment, naga::ShaderStage::Fragment),
        ] {
            file.stage(&crate::exact::exact((module, info), entry, stage, &values)?);
        }
    }
    file.number(own.len());
    for (line, sizes) in own {
        let (vertex, fragment) =
            own_program(line).ok_or_else(|| format!("not a program's line: {line}"))?;
        file.sizes(sizes);
        file.text(&vertex);
        file.text(&fragment);
    }
    Ok(file.0)
}

// The programs of a listing, each with the sizes of the canvases whose first
// screen draws with it, and the canvases.
#[derive(Default)]
struct Listed<'a> {
    framework: BTreeMap<&'a str, BTreeSet<&'a str>>,
    own: BTreeMap<&'a str, BTreeSet<&'a str>>,
    canvases: BTreeSet<&'a str>,
}

impl<'a> Listed<'a> {
    fn read(stages: &'a str) -> Result<Self, String> {
        let mut listed = Self::default();
        for line in stages.lines().filter(|line| !line.trim().is_empty()) {
            let mut fields = line.splitn(3, '|');
            let (Some(size), Some(canvas), Some(program)) =
                (fields.next(), fields.next(), fields.next())
            else {
                return Err(format!("not a stage line: {line}"));
            };
            let programs = if program.starts_with(OWN) {
                &mut listed.own
            } else {
                &mut listed.framework
            };
            let sizes = programs.entry(program).or_default();
            if !size.is_empty() {
                sizes.insert(size);
            }
            listed.canvases.insert(canvas);
        }
        Ok(listed)
    }
}

// What the line of a program of the app's own shader begins with.
const OWN: &str = "GLSL\t";

// The vertex and the fragment GLSL of a program's line, `GLSL`, the two texts,
// each after a tab. A vertical tab stands for the end of a line of the GLSL.
fn own_program(line: &str) -> Option<(String, String)> {
    let (vertex, fragment) = line.strip_prefix(OWN)?.split_once('\t')?;
    let text = |glsl: &str| glsl.replace('\u{b}', "\n");
    Some((text(vertex), text(fragment)))
}

// The constants a stage line lists, `NAME=VALUE` apart by commas.
fn pipeline_constants(listed: &str) -> Result<PipelineConstants, String> {
    listed
        .split(',')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (name, value) = pair
                .split_once('=')
                .ok_or_else(|| format!("not a constant: {pair}"))?;
            let value = value
                .parse::<f64>()
                .map_err(|error| format!("{pair}: {error}"))?;
            Ok((name.to_string(), value))
        })
        .collect()
}

// The file's text, written a field at a time.
#[derive(Default)]
struct Fields(String);

impl Fields {
    fn text(&mut self, text: &str) {
        self.0.push_str(&text.len().to_string());
        self.0.push(':');
        self.0.push_str(text);
    }

    fn sizes(&mut self, sizes: BTreeSet<&str>) {
        self.text(&sizes.into_iter().collect::<Vec<_>>().join(" "));
    }

    fn number(&mut self, number: impl ToString + Copy) {
        self.text(&number.to_string());
    }

    fn binding(&mut self, binding: naga::ResourceBinding) {
        self.number(binding.group);
        self.number(binding.binding);
    }

    fn stage(&mut self, stage: &Generated) {
        self.text(&stage.glsl);
        self.number(stage.blocks.len());
        for block in &stage.blocks {
            self.text(&block.name);
            self.number(u8::from(block.storage));
            self.binding(block.binding);
        }
        self.number(stage.textures.len());
        for texture in &stage.textures {
            self.text(&texture.name);
            self.number(u8::from(texture.storage));
            self.binding(texture.binding);
            self.number(u8::from(texture.sampler.is_some()));
            if let Some(sampler) = texture.sampler {
                self.binding(sampler);
            }
        }
        self.number(stage.varyings.len());
        for (name, location) in &stage.varyings {
            self.text(name);
            self.number(*location);
        }
        self.number(stage.clip_distance_count);
    }
}
