use super::*;

pub(super) fn write_float(out: &mut impl fmt::Write, v: f32) -> fmt::Result {
    if !v.is_finite() {
        return out.write_str(if v.is_nan() {
            "nan.0f"
        } else if v.is_sign_negative() {
            "-inf.0f"
        } else {
            "inf.0f"
        });
    }
    if v.abs() <= 16777216. && v.trunc() == v {
        let mut res = StackBuf::<16>::new();
        if v.is_sign_negative() {
            res.push(b'-');
        }
        let mut n = v.abs() as u32;
        let mut digits = [0u8; 10];
        let mut i = digits.len();
        loop {
            i -= 1;
            digits[i] = b'0' + (n % 10) as u8;
            n /= 10;
            if n == 0 {
                break;
            }
        }
        let _ = res.write_str(std::str::from_utf8(&digits[i..]).unwrap_or("0"));
        let _ = res.write_str(".0f");
        return out.write_str(res.as_str());
    }
    let mut raw = StackBuf::<32>::new();
    let _ = write!(raw, "{v:e}");
    let bytes = &raw.buf[..raw.len];
    let (mant, exponent, exp_abs) = match bytes.iter().position(|&b| b == b'e') {
        Some(e_pos) => {
            let exp_bytes = &bytes[e_pos + 1..];
            let (exp_neg, exp_digits) = match exp_bytes.first() {
                Some(b'-') => (true, &exp_bytes[1..]),
                Some(b'+') => (false, &exp_bytes[1..]),
                _ => (false, exp_bytes),
            };
            let mut abs: i32 = 0;
            for &b in exp_digits {
                abs = abs * 10 + i32::from(b - b'0');
            }
            (&bytes[..e_pos], if exp_neg { -abs } else { abs }, abs)
        }
        None => (bytes, 0, 0),
    };
    let digits = mant.iter().position(|&b| b == b'.').map_or(0, |dot| mant.len() - dot - 1);
    let mut res = StackBuf::<32>::new();
    if exponent >= -4 && v.abs() <= 16777216. {
        let places = digits as i32 - exponent;
        let _ = if places <= 0 {
            write!(res, "{v:.1}f")
        } else {
            write!(res, "{v:.prec$}f", prec = places as usize)
        };
    } else {
        let mut rounded = StackBuf::<32>::new();
        let _ = write!(rounded, "{v:.digits$e}");
        let rbytes = &rounded.buf[..rounded.len];
        let m = match rbytes.iter().position(|&b| b == b'e') {
            Some(pos) => &rbytes[..pos],
            None => mant,
        };
        let _ = res.write_str(std::str::from_utf8(m).unwrap_or(""));
        res.push(b'e');
        res.push(if exponent < 0 { b'-' } else { b'+' });
        let abs = exp_abs as u8;
        res.push(b'0' + abs / 10);
        res.push(b'0' + abs % 10);
        res.push(b'f');
    }
    out.write_str(res.as_str())
}

#[cfg(test)]
pub(super) fn float(v: f32) -> String {
    let mut s = String::with_capacity(16);
    let _ = write_float(&mut s, v);
    s
}

impl Emitter<'_> {
    fn type_of(&self, e: &Expr) -> Type {
        self.program.type_of(e, self.index).unwrap_or(Type::FLOAT)
    }
    pub(super) fn swizzle(&mut self, c: &[u8]) -> fmt::Result {
        self.write_char('.')?;
        for &i in c {
            self.write_char(component(i))?
        }
        Ok(())
    }
    pub(super) fn subscript(&mut self, e: &Expr, n: usize) -> fmt::Result {
        let suffix = self.suffix();
        match e {
            Expr::Int(x) if *x >= 0 && (*x as usize) < n => {
                self.write_char('[')?;
                self.write_i32(*x)?;
                self.write_char(']')
            }
            Expr::Uint(x) if (*x as usize) < n => {
                self.write_char('[')?;
                self.write_u32(*x)?;
                self.write_char(']')
            }
            _ => {
                let t = if self.wgsl() { "i32" } else { "int" };
                self.write_str("[clamp(")?;
                self.write_str(t)?;
                self.write_char('(')?;
                self.expr(e)?;
                self.write_str("), 0")?;
                self.write_str(suffix)?;
                self.write_str(", ")?;
                self.write_usize(n - 1)?;
                self.write_str(suffix)?;
                self.write_str(")]")
            }
        }
    }
    pub(super) fn args(&mut self, args: &[Expr]) -> fmt::Result {
        for (i, e) in args.iter().enumerate() {
            if i > 0 {
                self.write_str(", ")?
            }
            self.expr(e)?
        }
        Ok(())
    }
    fn input(&mut self, i: Input) -> fmt::Result {
        let wgsl = self.wgsl();
        match i {
            Input::Position => self.write_str(if wgsl { "loom_position" } else { "position" }),
            Input::Color => self.write_str(if wgsl { "loom_color" } else { "float4(color)" }),
            _ => {
                let name = i.name();
                if let Some((object, field)) =
                    ["instance", "surface"].into_iter().find_map(|k| name.strip_prefix(k).map(|v| (k, v)))
                {
                    if wgsl {
                        self.write_str("loom_")?
                    }
                    self.write_str(object)?;
                    self.write_char('.')?;
                    if field == "UV" {
                        self.write_str("uv")
                    } else {
                        self.write_char(field.as_bytes()[0].to_ascii_lowercase() as char)?;
                        self.write_str(&field[1..])
                    }
                } else {
                    self.write_str("u.")?;
                    self.write_str(name)
                }
            }
        }
    }
    pub(super) fn expr(&mut self, e: &Expr) -> fmt::Result {
        match e {
            Expr::Float(v) => write_float(self, *v),
            Expr::Int(i32::MIN) => self.write_str(if self.wgsl() { "i32(-2147483648)" } else { "(-2147483647 - 1)" }),
            Expr::Int(i) => {
                self.write_i32(*i)?;
                self.write_str(self.suffix())
            }
            Expr::Uint(i) => {
                self.write_u32(*i)?;
                self.write_char('u')
            }
            Expr::Bool(v) => self.write_str(if *v { "true" } else { "false" }),
            Expr::Local(i) => {
                self.write_char('v')?;
                self.write_usize(*i)
            }
            Expr::Global(i) => self.symbol('g', *i),
            Expr::Input(i) => self.input(*i),
            Expr::Argument(i) => {
                self.write_str("u.args")?;
                self.subscript(i, 8)
            }
            Expr::Unary(op, a) => {
                self.write_str(match op {
                    Unary::Negate => "(-",
                    Unary::Not => "(!",
                    Unary::BitNot => "(~",
                })?;
                self.expr(a)?;
                self.write_char(')')
            }
            Expr::Binary(op, a, b) => self.binary(*op, a, b),
            Expr::Select(c, a, b) => {
                if self.wgsl() {
                    self.write_str("select(")?;
                    self.expr(b)?;
                    self.write_str(", ")?;
                    self.expr(a)?;
                    self.write_str(", ")?;
                    self.expr(c)?;
                } else {
                    self.write_char('(')?;
                    self.expr(c)?;
                    self.write_str(" ? ")?;
                    self.expr(a)?;
                    self.write_str(" : ")?;
                    self.expr(b)?;
                }
                self.write_char(')')
            }
            Expr::Call(i, args) => {
                self.symbol('f', *i)?;
                self.write_char('(')?;
                self.args(args)?;
                if !self.wgsl() {
                    if !args.is_empty() {
                        self.write_str(", ")?
                    }
                    self.write_str(self.handles().1)?
                }
                self.write_char(')')
            }
            Expr::Intrinsic(k, args) => self.intrinsic(*k, args),
            Expr::Construct(t, args) => {
                self.write_ty(*t)?;
                self.write_char('(')?;
                if self.wgsl() && t.is_matrix() && args.len() == 1 {
                    for i in 0..t.components() {
                        if i != 0 {
                            self.write_str(", ")?
                        }
                        if i % (t.size as usize + 1) == 0 { self.expr(&args[0])? } else { self.write_str("0.0f")? }
                    }
                } else {
                    self.args(args)?
                }
                self.write_char(')')
            }
            Expr::Convert(s, a) => {
                let ty = Type { scalar: *s, ..self.type_of(a) };
                self.write_ty(ty)?;
                self.write_char('(')?;
                self.expr(a)?;
                self.write_char(')')
            }
            Expr::Swizzle(a, c) => {
                self.expr(a)?;
                self.swizzle(c)
            }
            Expr::Index(a, i) => {
                self.expr(a)?;
                self.subscript(i, self.type_of(a).len_for_index())
            }
            Expr::Sample(tex, uv, lod) => self.sample(*tex, uv, lod.as_deref()),
        }
    }
    fn symbol(&mut self, letter: char, i: usize) -> fmt::Result {
        self.write_prefix()?;
        self.write_char(letter)?;
        self.write_usize(i)
    }
    fn binary(&mut self, op: Binary, a: &Expr, b: &Expr) -> fmt::Result {
        self.write_char('(')?;
        self.expr(a)?;
        self.write_char(' ')?;
        self.write_str(op.name())?;
        self.write_char(' ')?;
        match op {
            Binary::Divide | Binary::Remainder if !self.wgsl() => {
                let ty = self.type_of(b);
                if ty.is_integer() {
                    self.write_str("select(")?;
                    self.expr(b)?;
                    self.write_str(", ")?;
                    self.write_ty(ty)?;
                    self.write_str("(1), ")?;
                    self.expr(b)?;
                    self.write_str(" == ")?;
                    self.write_ty(ty)?;
                    self.write_str("(0))")?;
                } else {
                    self.expr(b)?;
                }
            }
            Binary::ShiftLeft | Binary::ShiftRight => {
                let t = self.type_of(b);
                self.write_char('(')?;
                if self.wgsl() {
                    let ty = Type { scalar: Scalar::Uint, ..t };
                    self.write_ty(ty)?;
                    self.write_char('(')?;
                    self.expr(b)?;
                    if t.size > 1 {
                        self.write_str(") & ")?;
                        self.write_ty(ty)?;
                        self.write_str("(31u))")?;
                    } else {
                        self.write_str(") & 31u)")?;
                    }
                } else {
                    self.expr(b)?;
                    self.write_str(" & ")?;
                    self.write_ty(t)?;
                    self.write_str("(31))")?;
                }
            }
            _ => self.expr(b)?,
        }
        self.write_char(')')
    }
    fn intrinsic(&mut self, k: Intrinsic, args: &[Expr]) -> fmt::Result {
        use Intrinsic::*;
        let name = match (self.wgsl(), k) {
            (true, Rsqrt) => "inverseSqrt",
            (true, Dfdx) => "dpdx",
            (true, Dfdy) => "dpdy",
            (true, Faceforward) => "faceForward",
            (true, Round) => {
                self.write_str("(sign(")?;
                self.expr(&args[0])?;
                self.write_str(") * floor(abs(")?;
                self.expr(&args[0])?;
                return self.write_str(") + 0.5f))");
            }
            (false, Radians | Degrees) => {
                self.write_char('(')?;
                self.expr(&args[0])?;
                return self.write_str(if k == Radians { " * 0.017453292f)" } else { " * 57.29578f)" });
            }
            (_, Mod) | (true, Fmod) => {
                self.write_char('(')?;
                self.expr(&args[0])?;
                self.write_str(" - ")?;
                self.expr(&args[1])?;
                self.write_str(if k == Mod { " * floor(" } else { " * trunc(" })?;
                self.expr(&args[0])?;
                self.write_str(" / ")?;
                self.expr(&args[1])?;
                return self.write_str("))");
            }
            _ => k.name(),
        };
        self.write_str(name)?;
        self.write_char('(')?;
        self.args(args)?;
        self.write_char(')')
    }
    fn sample(&mut self, tex: Image, uv: &Expr, lod: Option<&Expr>) -> fmt::Result {
        let end = if self.wgsl() {
            match tex {
                Image::Input0 | Image::Input1 => {
                    self.write_str(if lod.is_some() { "textureSampleLevel(" } else { "textureSample(" })?;
                    self.write_str(if tex == Image::Input0 {
                        "loom_first, loom_sampler0, "
                    } else {
                        "loom_second, loom_sampler1, "
                    })?;
                    ")"
                }
                Image::Source => {
                    self.write_str("loom_pixel(loom_source, ")?;
                    ", u.sourceScale)"
                }
                Image::Layer => {
                    self.write_str("loom_pixel(loom_content, ")?;
                    ", u.contentScale)"
                }
            }
        } else {
            self.write_str(match tex {
                Image::Input0 => "float4(inputs.sample0(",
                Image::Input1 => "float4(inputs.sample1(",
                Image::Layer => "float4(layer.sample(",
                Image::Source => "float4(inputs.source(",
            })?;
            "))"
        };
        self.expr(uv)?;
        if let Some(lod) = lod {
            self.write_str(", ")?;
            self.expr(lod)?;
        }
        self.write_str(end)
    }
}
