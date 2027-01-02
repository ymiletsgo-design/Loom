use crate::*;
use std::fmt::{self, Write};

mod expr;

const MAX_SOURCE: usize = 16 << 20;
const SPACES: &str = "                                                                ";

const METAL_SCALARS: [[&str; 4]; 4] = [
    ["float", "float2", "float3", "float4"],
    ["int", "int2", "int3", "int4"],
    ["uint", "uint2", "uint3", "uint4"],
    ["bool", "bool2", "bool3", "bool4"],
];
const WGSL_SCALARS: [[&str; 4]; 4] = [
    ["f32", "vec2<f32>", "vec3<f32>", "vec4<f32>"],
    ["i32", "vec2<i32>", "vec3<i32>", "vec4<i32>"],
    ["u32", "vec2<u32>", "vec3<u32>", "vec4<u32>"],
    ["bool", "vec2<bool>", "vec3<bool>", "vec4<bool>"],
];
const METAL_MATS: [&str; 3] = ["float2x2", "float3x3", "float4x4"];
const WGSL_MATS: [&str; 3] = ["mat2x2<f32>", "mat3x3<f32>", "mat4x4<f32>"];

struct StackBuf<const N: usize> {
    buf: [u8; N],
    len: usize,
}

impl<const N: usize> StackBuf<N> {
    fn new() -> Self {
        Self { buf: [0; N], len: 0 }
    }

    fn push(&mut self, b: u8) {
        self.buf[self.len] = b;
        self.len += 1;
    }

    fn as_str(&self) -> &str {
        std::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }
}

impl<const N: usize> Write for StackBuf<N> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let bytes = s.as_bytes();
        let end = self.len + bytes.len();
        if end > N {
            return Err(fmt::Error);
        }
        self.buf[self.len..end].copy_from_slice(bytes);
        self.len = end;
        Ok(())
    }
}

impl Program {
    pub fn valid_name(name: &str) -> bool {
        !name.is_empty()
            && name.len() <= 64
            && !name.as_bytes()[0].is_ascii_digit()
            && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
    }

    pub fn metal_source(&self, name: &str) -> Result<String> {
        if !Self::valid_name(name) {
            return Err("bad shader name".into());
        }
        self.check(true)?;
        Emitter::new(self, Target::Metal(name)).module()
    }
    pub fn wgsl_source(&self) -> Result<String> {
        self.check(true)?;
        Emitter::new(self, Target::Wgsl).module()
    }
}

pub fn fill_uniforms(size: [f32; 2], sides: [usize; 2], seconds: f32, arguments: &[[f32; 4]; 8]) -> [f32; 48] {
    let density = [sides[0] as f32 / size[0], sides[1] as f32 / size[1]];
    let target = [(size[0] * density[0]).ceil(), (size[1] * density[1]).ceil()];
    let mut values = [0.; 48];
    values[..4].copy_from_slice(&[size[0], size[1], seconds, density[0]]);
    values[4..36].copy_from_slice(arguments.as_flattened());
    values[38..40].copy_from_slice(&target);
    values[44..46].copy_from_slice(&density);
    values
}

#[derive(Clone, Copy)]
enum Target<'a> {
    Metal(&'a str),
    Wgsl,
}

struct Emitter<'a> {
    program: &'a Program,
    target: Target<'a>,
    prefix: StackBuf<72>,
    index: usize,
    loops: usize,
    temporaries: usize,
    out: String,
}

impl Write for Emitter<'_> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        if s.len() > MAX_SOURCE - self.out.len() {
            return Err(fmt::Error);
        }
        self.out.push_str(s);
        Ok(())
    }

    fn write_char(&mut self, c: char) -> fmt::Result {
        if c.len_utf8() > MAX_SOURCE - self.out.len() {
            return Err(fmt::Error);
        }
        self.out.push(c);
        Ok(())
    }
}

impl<'a> Emitter<'a> {
    fn new(program: &'a Program, target: Target<'a>) -> Self {
        let mut prefix = StackBuf::<72>::new();
        let cap = match target {
            Target::Metal(name) => {
                let _ = prefix.write_str("ls_");
                let _ = prefix.write_str(name);
                prefix.push(b'_');
                1024
            }
            Target::Wgsl => {
                prefix.push(b'l');
                4096
            }
        };
        Self { program, target, prefix, index: 0, loops: 0, temporaries: 0, out: String::with_capacity(cap) }
    }

    fn wgsl(&self) -> bool {
        matches!(self.target, Target::Wgsl)
    }
    fn entry(&self) -> bool {
        self.index + 1 == self.program.functions.len()
    }
    fn suffix(&self) -> &'static str {
        if self.wgsl() { "i" } else { "" }
    }

    fn write_prefix(&mut self) -> fmt::Result {
        let bytes = &self.prefix.buf[..self.prefix.len];
        let s = std::str::from_utf8(bytes).unwrap_or("");
        if s.len() > MAX_SOURCE - self.out.len() {
            return Err(fmt::Error);
        }
        self.out.push_str(s);
        Ok(())
    }

    fn write_usize(&mut self, mut n: usize) -> fmt::Result {
        let mut buf = [0u8; 20];
        let mut i = buf.len();
        loop {
            i -= 1;
            buf[i] = b'0' + (n % 10) as u8;
            n /= 10;
            if n == 0 {
                break;
            }
        }
        self.write_str(std::str::from_utf8(&buf[i..]).unwrap_or(""))
    }

    fn write_u32(&mut self, n: u32) -> fmt::Result {
        self.write_usize(n as usize)
    }

    fn write_i32(&mut self, n: i32) -> fmt::Result {
        if n < 0 {
            self.write_char('-')?;
            self.write_u32(n.unsigned_abs())
        } else {
            self.write_u32(n as u32)
        }
    }

    fn write_indent(&mut self, indent: usize) -> fmt::Result {
        let mut left = indent * 4;
        while left > 0 {
            let take = left.min(SPACES.len());
            self.write_str(&SPACES[..take])?;
            left -= take;
        }
        Ok(())
    }

    fn write_shape(&mut self, t: Type) -> fmt::Result {
        if self.wgsl() {
            if t.columns > 1 && t.columns == t.size && (2..=4).contains(&t.size) && t.scalar == Scalar::Float {
                return self.write_str(WGSL_MATS[(t.size - 2) as usize]);
            }
            if t.columns == 1 && (1..=4).contains(&t.size) {
                return self.write_str(WGSL_SCALARS[t.scalar as usize][(t.size - 1) as usize]);
            }
            let base = match t.scalar {
                Scalar::Float => "f32",
                Scalar::Int => "i32",
                Scalar::Uint => "u32",
                Scalar::Bool => "bool",
            };
            if t.columns > 1 {
                write!(self, "mat{}x{}<{base}>", t.columns, t.size)
            } else if t.size > 1 {
                write!(self, "vec{}<{base}>", t.size)
            } else {
                self.write_str(base)
            }
        } else {
            if t.columns > 1 && t.columns == t.size && (2..=4).contains(&t.size) && t.scalar == Scalar::Float {
                return self.write_str(METAL_MATS[(t.size - 2) as usize]);
            }
            if t.columns == 1 && (1..=4).contains(&t.size) {
                return self.write_str(METAL_SCALARS[t.scalar as usize][(t.size - 1) as usize]);
            }
            self.write_str(t.scalar.name())?;
            if t.columns > 1 {
                self.write_usize(t.columns as usize)?;
                self.write_char('x')?;
            }
            if t.size > 1 {
                self.write_usize(t.size as usize)?;
            }
            Ok(())
        }
    }

    fn write_ty(&mut self, t: Type) -> fmt::Result {
        if self.wgsl() && t.is_array() {
            self.write_str("array<")?;
            self.write_shape(t)?;
            self.write_str(", ")?;
            self.write_usize(t.count as usize)?;
            self.write_char('>')
        } else {
            self.write_shape(t)
        }
    }

    fn module(mut self) -> Result<String> {
        self.emit().map_err(|_| "shader source is too large".to_string())?;
        Ok(self.out)
    }

    fn emit(&mut self) -> fmt::Result {
        let program = self.program;
        if self.wgsl() {
            self.write_str(if program.kind == Kind::Material {
                include_str!("scene.wgsl")
            } else {
                include_str!("prelude.wgsl")
            })?;
        }
        for (index, (&t, values)) in program.globals.iter().zip(&program.global_values).enumerate() {
            match (self.wgsl(), t.is_array()) {
                (true, true) => {
                    self.write_str("var<private> ")?;
                    self.write_prefix()?;
                    self.write_char('g')?;
                    self.write_usize(index)?;
                    self.write_str(": ")?;
                    self.write_ty(t)?;
                    self.write_str(" = ")?;
                    self.write_ty(t)?;
                    self.write_char('(')?;
                }
                (true, false) => {
                    self.write_str("const ")?;
                    self.write_prefix()?;
                    self.write_char('g')?;
                    self.write_usize(index)?;
                    self.write_str(": ")?;
                    self.write_ty(t)?;
                    self.write_str(" = ")?;
                }
                (false, true) => {
                    self.write_str("constant ")?;
                    self.write_ty(t)?;
                    self.write_char(' ')?;
                    self.write_prefix()?;
                    self.write_char('g')?;
                    self.write_usize(index)?;
                    self.write_char('[')?;
                    self.write_usize(t.count as usize)?;
                    self.write_str("] = {")?;
                }
                (false, false) => {
                    self.write_str("constant ")?;
                    self.write_ty(t)?;
                    self.write_char(' ')?;
                    self.write_prefix()?;
                    self.write_char('g')?;
                    self.write_usize(index)?;
                    self.write_str(" = ")?;
                }
            }
            self.args(values)?;
            if t.is_array() {
                self.write_char(if self.wgsl() { ')' } else { '}' })?
            }
            self.write_str(";\n")?;
        }
        for (index, f) in program.functions.iter().enumerate() {
            self.index = index;
            self.header(f)?;
            self.block(&f.body, 1)?;
            self.write_str("    ")?;
            self.ret(None, false)?;
            self.write_str("}\n")?;
        }
        if self.wgsl() && program.kind == Kind::Place {
            self.write_str(include_str!("placed.wgsl"))?
        }
        Ok(())
    }

    fn handles(&self) -> (&'static str, &'static str) {
        match self.program.kind {
            Kind::Material => {
                ("constant LoomSceneUniforms &u, LoomShaderInputs inputs, LoomSurface surface", "u, inputs, surface")
            }
            Kind::Layer => ("constant LoomUniforms &u, LoomShaderInputs inputs, LoomContent layer", "u, inputs, layer"),
            Kind::Instance => {
                ("constant LoomUniforms &u, LoomShaderInputs inputs, LoomInstance instance", "u, inputs, instance")
            }
            Kind::Place => ("constant LoomUniforms &u, LoomInstance instance", "u, instance"),
            _ => ("constant LoomUniforms &u, LoomShaderInputs inputs", "u, inputs"),
        }
    }

    fn header(&mut self, f: &Function) -> fmt::Result {
        let kind = self.program.kind;
        if self.entry() {
            match self.target {
                Target::Metal(name) => {
                    self.write_str("LOOM_")?;
                    self.write_str(kind.macro_name())?;
                    self.write_char('(')?;
                    self.write_str(name)?;
                    self.write_str(") {\n")?;
                }
                Target::Wgsl => {
                    self.write_str(match kind {
                        Kind::Place => include_str!("place.wgsl"),
                        Kind::Material => include_str!("material.wgsl"),
                        Kind::Instance => include_str!("instance.wgsl"),
                        _ => include_str!("fragment.wgsl"),
                    })?;
                    if kind == Kind::Color {
                        self.write_str(include_str!("color.wgsl"))?
                    }
                }
            }
        } else {
            if self.wgsl() {
                self.write_str("fn ")?;
                self.write_prefix()?;
                self.write_char('f')?;
                self.write_usize(self.index)?;
                self.write_char('(')?;
            } else {
                self.write_str("static ")?;
                self.write_ty(f.returns)?;
                self.write_char(' ')?;
                self.write_prefix()?;
                self.write_char('f')?;
                self.write_usize(self.index)?;
                self.write_char('(')?;
            }
            for (i, &t) in f.locals.iter().take(f.parameters).enumerate() {
                if i != 0 {
                    self.write_str(", ")?
                }
                if self.wgsl() {
                    self.write_char('p')?;
                    self.write_usize(i)?;
                    self.write_str(": ")?;
                    self.write_ty(t)?;
                } else {
                    self.write_ty(t)?;
                    self.write_str(" v")?;
                    self.write_usize(i)?;
                }
            }
            if self.wgsl() {
                self.write_str(") -> ")?;
                self.write_ty(f.returns)?;
                self.write_str(" {\n")?;
            } else {
                if f.parameters > 0 {
                    self.write_str(", ")?
                }
                self.write_str(self.handles().0)?;
                self.write_str(") {\n")?;
            }
        }
        for (i, &t) in f.locals.iter().enumerate() {
            if self.wgsl() {
                self.write_str("    var v")?;
                self.write_usize(i)?;
                self.write_str(": ")?;
                self.write_ty(t)?;
                if i < f.parameters {
                    self.write_str(" = p")?;
                    self.write_usize(i)?;
                }
                self.write_str(";\n")?;
            } else if i >= f.parameters {
                self.write_str("    ")?;
                self.write_ty(t)?;
                self.write_str(" v")?;
                self.write_usize(i)?;
                if t.is_array() {
                    self.write_char('[')?;
                    self.write_usize(t.count as usize)?;
                    self.write_str("] = {};\n")?;
                } else {
                    self.write_str(" = ")?;
                    self.write_zero(t)?;
                    self.write_str(";\n")?;
                }
            }
        }
        Ok(())
    }

    fn write_zero(&mut self, t: Type) -> fmt::Result {
        if self.wgsl() {
            self.write_ty(t)?;
            self.write_str("()")
        } else if t == Type::BOOL {
            self.write_str("false")
        } else {
            self.write_ty(t)?;
            self.write_str("(0)")
        }
    }

    fn ret(&mut self, e: Option<&Expr>, explicit: bool) -> fmt::Result {
        let (before, after) = match (self.entry(), self.wgsl(), self.program.kind) {
            (true, true, Kind::Distortion) => ("loom_pixel(loom_content, ", ", u.contentScale)"),
            (true, true, Kind::Fill) => ("loom_covered(", ")"),
            (true, false, kind) if !matches!(kind, Kind::Distortion | Kind::Place) => ("half4(", ")"),
            _ => ("", ""),
        };
        self.write_str("return ")?;
        self.write_str(before)?;
        if let Some(e) = e {
            self.expr(e)?
        } else if explicit && !self.wgsl() {
            self.write_char('0')?
        } else {
            self.write_zero(self.program.functions[self.index].returns)?
        }
        self.write_str(after)?;
        self.write_str(";\n")
    }

    fn block(&mut self, body: &[Stmt], indent: usize) -> fmt::Result {
        let f = &self.program.functions[self.index];
        for s in body {
            self.write_indent(indent)?;
            match s {
                Stmt::Assign(slot, path, e) => {
                    if let Some(PathStep::Swizzle(lanes)) = path.last()
                        && self.wgsl()
                        && lanes.len() > 1
                    {
                        self.temporaries += 1;
                        let tmp = self.temporaries;
                        self.write_str("{\n")?;
                        self.write_indent(indent)?;
                        self.write_str("    let lt")?;
                        self.write_usize(tmp)?;
                        self.write_str(" = ")?;
                        self.expr(e)?;
                        self.write_str(";\n")?;
                        for (i, &lane) in lanes.iter().enumerate() {
                            self.write_indent(indent)?;
                            self.write_str("    ")?;
                            self.destination(*slot, &path[..path.len() - 1])?;
                            self.write_char('.')?;
                            self.write_char(component(lane))?;
                            self.write_str(" = lt")?;
                            self.write_usize(tmp)?;
                            self.write_char('.')?;
                            self.write_char(component(i as u8))?;
                            self.write_str(";\n")?;
                        }
                        self.write_indent(indent)?;
                        self.write_str("}\n")?;
                    } else {
                        self.destination(*slot, path)?;
                        self.write_str(" = ")?;
                        self.expr(e)?;
                        self.write_str(";\n")?;
                    }
                }
                Stmt::Branch(cond, yes, no) => {
                    self.write_str("if (")?;
                    self.expr(cond)?;
                    self.write_str(") {\n")?;
                    self.block(yes, indent + 1)?;
                    if !no.is_empty() {
                        self.write_indent(indent)?;
                        self.write_str("} else {\n")?;
                        self.block(no, indent + 1)?;
                    }
                    self.write_indent(indent)?;
                    self.write_str("}\n")?;
                }
                Stmt::Loop { slot, start, count, step, body } => {
                    let loop_id = self.loops;
                    let i = self.suffix();
                    if self.wgsl() {
                        self.write_str("for (var lk")?;
                        self.write_usize(loop_id)?;
                        self.write_str(": i32 = 0i; lk")?;
                    } else {
                        self.write_str("for (int lk")?;
                        self.write_usize(loop_id)?;
                        self.write_str(" = 0; lk")?;
                    }
                    self.write_usize(loop_id)?;
                    self.write_str(" < ")?;
                    self.write_usize(*count)?;
                    self.write_str(i)?;
                    self.write_str("; lk")?;
                    self.write_usize(loop_id)?;
                    self.write_str("++) {\n")?;
                    self.write_indent(indent)?;
                    self.write_str("    v")?;
                    self.write_usize(*slot)?;
                    self.write_str(" = ")?;
                    self.write_ty(f.locals[*slot])?;
                    self.write_char('(')?;
                    self.expr(&Expr::Int(*start))?;
                    self.write_str(" + lk")?;
                    self.write_usize(loop_id)?;
                    self.write_str(" * ")?;
                    self.expr(&Expr::Int(*step))?;
                    self.write_str(");\n")?;
                    self.loops += 1;
                    self.block(body, indent + 1)?;
                    self.loops -= 1;
                    self.write_indent(indent)?;
                    self.write_str("}\n")?;
                }
                Stmt::Result(e) => self.ret(e.as_ref(), true)?,
                Stmt::Exit => self.write_str("break;\n")?,
                Stmt::Skip => self.write_str("continue;\n")?,
            }
        }
        Ok(())
    }

    fn destination(&mut self, slot: usize, path: &[PathStep]) -> fmt::Result {
        let mut t = self.program.functions[self.index].locals[slot];
        self.write_char('v')?;
        self.write_usize(slot)?;
        for step in path {
            match step {
                PathStep::Index(i) => {
                    self.subscript(i, t.len_for_index())?;
                    t = t.element()
                }
                PathStep::Swizzle(c) => self.swizzle(c)?,
            }
        }
        Ok(())
    }
}

fn component(k: u8) -> char {
    b"xyzw"[k as usize] as char
}

#[cfg(test)]
mod tests;
