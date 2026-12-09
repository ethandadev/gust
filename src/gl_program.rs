//! Strictly bounded shader and program state for the fixed WebGL pipeline.
//! This validates a tiny GLSL ES 1.00 subset; it is not a GLSL compiler.
use std::collections::HashMap;

const MAX_OBJECTS: usize = 1024;
const MAX_SOURCE: usize = 16 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShaderKind {
    Vertex,
    Fragment,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Executable {
    pub attribute_name: String,
    pub color: [f32; 4],
}
#[derive(Clone, Debug)]
enum Compiled {
    Vertex(String),
    Fragment([f32; 4]),
}
struct Shader {
    kind: ShaderKind,
    source: String,
    compiled: Option<Compiled>,
    log: String,
}
#[derive(Default)]
struct Program {
    attached: Vec<u32>,
    executable: Option<Executable>,
    log: String,
}
#[derive(Default)]
pub struct ProgramState {
    shaders: HashMap<u32, Shader>,
    programs: HashMap<u32, Program>,
    next_id: u32,
    current: Option<u32>,
    current_executable: Option<Executable>,
}

impl ProgramState {
    fn id(&mut self) -> Option<u32> {
        self.next_id = self.next_id.checked_add(1)?;
        Some(self.next_id)
    }
    pub fn create_shader(&mut self, kind: ShaderKind) -> Option<u32> {
        if self.shaders.len() >= MAX_OBJECTS {
            return None;
        }
        let id = self.id()?;
        self.shaders.insert(
            id,
            Shader {
                kind,
                source: String::new(),
                compiled: None,
                log: String::new(),
            },
        );
        Some(id)
    }
    pub fn shader_source(&mut self, id: u32, source: &str) -> bool {
        let Some(shader) = self.shaders.get_mut(&id) else {
            return false;
        };
        if source.len() > MAX_SOURCE {
            return false;
        }
        // Changing source does not change the previously compiled executable.
        shader.source = source.into();
        true
    }
    pub fn compile_shader(&mut self, id: u32) -> bool {
        let Some(shader) = self.shaders.get_mut(&id) else {
            return false;
        };
        match parse(shader.kind, &shader.source) {
            Ok(value) => {
                shader.compiled = Some(value);
                shader.log.clear();
            }
            Err(error) => {
                shader.compiled = None;
                shader.log = error.into();
            }
        }
        true
    }
    pub fn shader_compile_status(&self, id: u32) -> Option<bool> {
        self.shaders.get(&id).map(|s| s.compiled.is_some())
    }
    pub fn shader_info_log(&self, id: u32) -> Option<&str> {
        self.shaders.get(&id).map(|s| s.log.as_str())
    }
    pub fn shader_kind(&self, id: u32) -> Option<ShaderKind> {
        self.shaders.get(&id).map(|s| s.kind)
    }
    #[cfg(test)]
    pub fn shader_source_text(&self, id: u32) -> Option<&str> {
        self.shaders.get(&id).map(|s| s.source.as_str())
    }
    pub fn create_program(&mut self) -> Option<u32> {
        if self.programs.len() >= MAX_OBJECTS {
            return None;
        }
        let id = self.id()?;
        self.programs.insert(id, Program::default());
        Some(id)
    }
    pub fn attach_shader(&mut self, program: u32, shader: u32) -> bool {
        let Some(kind) = self.shaders.get(&shader).map(|s| s.kind) else {
            return false;
        };
        let Some(p) = self.programs.get_mut(&program) else {
            return false;
        };
        if p.attached
            .iter()
            .any(|id| self.shaders.get(id).is_some_and(|s| s.kind == kind))
        {
            return false;
        }
        p.attached.push(shader);
        true
    }
    pub fn link_program(&mut self, id: u32) -> bool {
        let Some(program) = self.programs.get_mut(&id) else {
            return false;
        };
        let mut vertex = None;
        let mut fragment = None;
        let mut valid = true;
        for shader in &program.attached {
            match self.shaders.get(shader).and_then(|s| s.compiled.as_ref()) {
                Some(Compiled::Vertex(name)) if vertex.is_none() => vertex = Some(name.clone()),
                Some(Compiled::Fragment(color)) if fragment.is_none() => fragment = Some(*color),
                _ => valid = false,
            }
        }
        if let (true, Some(attribute_name), Some(color)) = (valid, vertex, fragment) {
            program.executable = Some(Executable {
                attribute_name,
                color,
            });
            program.log.clear();
            if self.current == Some(id) {
                self.current_executable = program.executable.clone();
            }
        } else {
            program.executable = None;
            program.log =
                "link requires one compiled vertex shader and one compiled fragment shader".into();
        }
        true
    }
    pub fn program_link_status(&self, id: u32) -> Option<bool> {
        self.programs.get(&id).map(|p| p.executable.is_some())
    }
    pub fn program_info_log(&self, id: u32) -> Option<&str> {
        self.programs.get(&id).map(|p| p.log.as_str())
    }
    pub fn executable(&self, id: u32) -> Option<&Executable> {
        self.programs.get(&id)?.executable.as_ref()
    }
    pub fn use_program(&mut self, id: Option<u32>) -> bool {
        if let Some(id) = id {
            if self.executable(id).is_none() {
                return false;
            }
        }
        self.current_executable = id.and_then(|id| self.executable(id).cloned());
        self.current = id;
        true
    }
    pub fn current_executable(&self) -> Option<&Executable> {
        self.current_executable.as_ref()
    }
}

// Tokenization is intentionally strict: unsupported operators, directives,
// declarations and trailing tokens are rejected rather than silently ignored.
fn tokens(source: &str) -> Result<Vec<&str>, &'static str> {
    let bytes = source.as_bytes();
    let mut i = 0;
    let mut out = Vec::new();
    while i < bytes.len() {
        if bytes[i].is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if bytes[i..].starts_with(b"//") {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if bytes[i..].starts_with(b"/*") {
            i += 2;
            while i + 1 < bytes.len() && &bytes[i..i + 2] != b"*/" {
                i += 1;
            }
            if i + 1 >= bytes.len() {
                return Err("unterminated comment");
            }
            i += 2;
            continue;
        }
        let start = i;
        if bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' {
            i += 1;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
        } else if bytes[i].is_ascii_digit()
            || bytes[i] == b'.'
            || bytes[i] == b'-'
            || bytes[i] == b'+'
        {
            if bytes[i] == b'-' || bytes[i] == b'+' {
                i += 1;
            }
            let mut digits = 0;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
                digits += 1;
            }
            if i < bytes.len() && bytes[i] == b'.' {
                i += 1;
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    i += 1;
                    digits += 1;
                }
            }
            if digits == 0 {
                return Err("invalid number");
            }
            if i < bytes.len() && (bytes[i] == b'e' || bytes[i] == b'E') {
                i += 1;
                if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
                    i += 1;
                }
                let exp = i;
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    i += 1;
                }
                if exp == i {
                    return Err("invalid exponent");
                }
            }
        } else if b";(){},=".contains(&bytes[i]) {
            i += 1;
        } else {
            return Err("unsupported character or syntax");
        }
        out.push(&source[start..i]);
    }
    Ok(out)
}
fn parse(kind: ShaderKind, source: &str) -> Result<Compiled, &'static str> {
    let t = tokens(source)?;
    match kind {
        ShaderKind::Vertex => {
            if t.len() != 14
                || t[0..2] != ["attribute", "vec4"]
                || t[3..]
                    != [
                        ";",
                        "void",
                        "main",
                        "(",
                        ")",
                        "{",
                        "gl_Position",
                        "=",
                        t[2],
                        ";",
                        "}",
                    ]
            {
                return Err("unsupported vertex shader");
            }
            let name = t[2];
            if name.starts_with("gl_")
                || name.starts_with("webgl_")
                || name.starts_with("_webgl_")
                || matches!(
                    name,
                    "attribute"
                        | "const"
                        | "uniform"
                        | "varying"
                        | "break"
                        | "continue"
                        | "do"
                        | "for"
                        | "while"
                        | "if"
                        | "else"
                        | "in"
                        | "out"
                        | "inout"
                        | "float"
                        | "int"
                        | "void"
                        | "bool"
                        | "true"
                        | "false"
                        | "lowp"
                        | "mediump"
                        | "highp"
                        | "precision"
                        | "invariant"
                        | "discard"
                        | "return"
                        | "mat2"
                        | "mat3"
                        | "mat4"
                        | "vec2"
                        | "vec3"
                        | "vec4"
                        | "ivec2"
                        | "ivec3"
                        | "ivec4"
                        | "bvec2"
                        | "bvec3"
                        | "bvec4"
                        | "sampler2D"
                        | "samplerCube"
                        | "struct"
                        | "main"
                )
                || !name.as_bytes()[0].is_ascii_alphabetic() && !name.starts_with('_')
            {
                return Err("invalid attribute name");
            }
            Ok(Compiled::Vertex(name.into()))
        }
        ShaderKind::Fragment => {
            let t = if t.starts_with(&["precision", "mediump", "float", ";"]) {
                &t[4..]
            } else {
                &t[..]
            };
            if t.len() != 19
                || t[0..9]
                    != [
                        "void",
                        "main",
                        "(",
                        ")",
                        "{",
                        "gl_FragColor",
                        "=",
                        "vec4",
                        "(",
                    ]
                || t[10] != ","
                || t[12] != ","
                || t[14] != ","
                || t[16..] != [")", ";", "}"]
            {
                return Err("unsupported fragment shader");
            }
            let mut color = [0.0; 4];
            for (out, i) in color.iter_mut().zip([9, 11, 13, 15]) {
                *out = t[i].parse::<f32>().map_err(|_| "invalid color literal")?;
                if !out.is_finite() {
                    return Err("non-finite color literal");
                }
            }
            Ok(Compiled::Fragment(color))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compiles_and_links_supported_subset() {
        let mut state = ProgramState::default();
        let v = state.create_shader(ShaderKind::Vertex).unwrap();
        let f = state.create_shader(ShaderKind::Fragment).unwrap();
        state.shader_source(v, "/* position */ attribute vec4 position; // comment\n void main(){gl_Position=position;}");
        state.shader_source(
            f,
            "precision mediump float; void main(){gl_FragColor=vec4(1.0, 0., .5, 1.);}",
        );
        assert_eq!(state.shader_kind(v), Some(ShaderKind::Vertex));
        assert_eq!(state.shader_kind(f), Some(ShaderKind::Fragment));
        assert!(state
            .shader_source_text(v)
            .unwrap()
            .contains("gl_Position=position"));
        assert_eq!(state.shader_kind(u32::MAX), None);
        assert_eq!(state.shader_source_text(u32::MAX), None);
        state.compile_shader(v);
        state.compile_shader(f);
        assert_eq!(state.shader_compile_status(v), Some(true));
        assert_eq!(state.shader_compile_status(f), Some(true));
        let p = state.create_program().unwrap();
        assert!(state.attach_shader(p, v));
        assert!(state.attach_shader(p, f));
        state.link_program(p);
        assert_eq!(state.program_link_status(p), Some(true));
        assert_eq!(state.program_info_log(p), Some(""));
        assert!(state.use_program(Some(p)));
        assert_eq!(
            state.current_executable().unwrap(),
            &Executable {
                attribute_name: "position".into(),
                color: [1.0, 0.0, 0.5, 1.0]
            }
        );
    }
    #[test]
    fn rejects_second_shader_of_same_kind_without_changing_attachments() {
        let mut s = ProgramState::default();
        let v = s.create_shader(ShaderKind::Vertex).unwrap();
        let other_v = s.create_shader(ShaderKind::Vertex).unwrap();
        let f = s.create_shader(ShaderKind::Fragment).unwrap();
        s.shader_source(v, "attribute vec4 p; void main(){gl_Position=p;}");
        s.shader_source(f, "void main(){gl_FragColor=vec4(1.,0.,0.,1.);}");
        s.compile_shader(v);
        s.compile_shader(f);
        let p = s.create_program().unwrap();
        assert!(s.attach_shader(p, v));
        assert!(!s.attach_shader(p, v));
        assert!(!s.attach_shader(p, other_v));
        assert!(s.attach_shader(p, f));
        assert!(s.link_program(p));
        assert_eq!(s.program_link_status(p), Some(true));
    }
    #[test]
    fn failed_relink_preserves_current_executable_until_unbound() {
        let mut s = ProgramState::default();
        let v = s.create_shader(ShaderKind::Vertex).unwrap();
        let f = s.create_shader(ShaderKind::Fragment).unwrap();
        s.shader_source(v, "attribute vec4 p; void main(){gl_Position=p;}");
        s.shader_source(f, "void main(){gl_FragColor=vec4(1.,0.,0.,1.);}");
        s.compile_shader(v);
        s.compile_shader(f);
        let p = s.create_program().unwrap();
        s.attach_shader(p, v);
        s.attach_shader(p, f);
        s.link_program(p);
        assert!(s.use_program(Some(p)));
        s.shader_source(f, "invalid");
        s.compile_shader(f);
        s.link_program(p);
        assert_eq!(s.program_link_status(p), Some(false));
        assert_eq!(s.current_executable().unwrap().color, [1., 0., 0., 1.]);
        assert!(!s.use_program(Some(p)));
        assert!(s.current_executable().is_some());
        assert!(s.use_program(None));
        assert!(s.current_executable().is_none());
    }
    #[test]
    fn successful_relink_updates_current_executable() {
        let mut s = ProgramState::default();
        let v = s.create_shader(ShaderKind::Vertex).unwrap();
        let f = s.create_shader(ShaderKind::Fragment).unwrap();
        s.shader_source(v, "attribute vec4 p; void main(){gl_Position=p;}");
        s.shader_source(f, "void main(){gl_FragColor=vec4(1.,0.,0.,1.);}");
        s.compile_shader(v);
        s.compile_shader(f);
        let p = s.create_program().unwrap();
        s.attach_shader(p, v);
        s.attach_shader(p, f);
        s.link_program(p);
        assert!(s.use_program(Some(p)));
        s.shader_source(f, "void main(){gl_FragColor=vec4(0.,1.,0.,1.);}");
        s.compile_shader(f);
        s.link_program(p);
        assert_eq!(s.current_executable().unwrap().color, [0., 1., 0., 1.]);
    }
    #[test]
    fn rejects_reserved_webgl_attribute_prefixes() {
        let mut state = ProgramState::default();
        let vertex = state.create_shader(ShaderKind::Vertex).unwrap();
        for (name, expected) in [
            ("webgl_position", false),
            ("_webgl_position", false),
            ("position_webgl_", true),
        ] {
            let source = format!("attribute vec4 {name}; void main(){{gl_Position={name};}}");
            assert!(state.shader_source(vertex, &source));
            assert!(state.compile_shader(vertex));
            assert_eq!(
                state.shader_compile_status(vertex),
                Some(expected),
                "{name}"
            );
        }
    }

    #[test]
    fn rejects_unsupported_and_failed_links() {
        let mut s = ProgramState::default();
        let v = s.create_shader(ShaderKind::Vertex).unwrap();
        for src in [
            "attribute vec4 p; void main(){gl_Position=p*2.;}",
            "attribute vec4 p; void main(){gl_Position=p;} garbage",
            "attribute vec4 p; void main(){gl_Position=p;} /* unterminated",
        ] {
            s.shader_source(v, src);
            s.compile_shader(v);
            assert_eq!(s.shader_compile_status(v), Some(false));
            assert!(!s.shader_info_log(v).unwrap().is_empty());
        }
        let p = s.create_program().unwrap();
        s.attach_shader(p, v);
        s.link_program(p);
        assert_eq!(s.program_link_status(p), Some(false));
        assert!(!s.program_info_log(p).unwrap().is_empty());
        assert_eq!(s.program_info_log(u32::MAX), None);
        assert!(!s.use_program(Some(p)));
    }
}
