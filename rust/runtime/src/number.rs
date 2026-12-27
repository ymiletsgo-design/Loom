pub fn double_text(d: f64) -> String {
    if d.round() == d && d.abs() < 1e15 {
        return (d as i64).to_string();
    }
    description(d)
}

pub(crate) use loom_numbers::description;

pub fn parse_double(text: &str) -> Option<f64> {
    crate::builtins::numeric::parse_double(text)
}

pub fn parse_int(text: &str) -> Option<i64> {
    text.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn doubles_print_as_swift_prints_them() {
        let cases: &[(u64, &str)] = &[
            (4591870180066957722, "0.1"),
            (4602678819172646912, "0.5"),
            (13835621005235585024, "-2.25"),
            (4831355200913801216, "1000000000000000.0"),
            (4846369599423283200, "1e+16"),
            (4835858800541171712, "2000000000000000.0"),
            (4845873199050653696, "9007199254740992.0"),
            (4921056587992461136, "1e+21"),
            (9097811302482466869, "1.5e+300"),
            (4547007122018943789, "0.0001"),
            (4532020583610935537, "1e-05"),
            (4548684680454221981, "0.0001234"),
            (4504762867522569078, "1.5e-07"),
            (4728057454355411894, "123456789.123"),
            (4614256656552045848, "3.141592653589793"),
            (4599676419421066581, "0.3333333333333333"),
            (1, "5e-324"),
            (9218868437227405311, "1.7976931348623157e+308"),
            (9223372036854775808, "0"),
            (9218868437227405312, "inf"),
            (18442240474082181120, "-inf"),
            (9221120237041090560, "nan"),
            (4846369599423283201, "1.0000000000000002e+16"),
            (4847542438873900484, "1.2345678901234568e+16"),
            (4599075939470750516, "0.30000000000000004"),
            (118622047889322841, "1e-300"),
            (6103021453049119613, "1e+100"),
        ];
        for (bits, text) in cases {
            assert_eq!(
                double_text(f64::from_bits(*bits)),
                *text,
                "{}",
                f64::from_bits(*bits)
            );
        }
        assert_eq!(
            description(9_007_199_254_740_994.0),
            "9.007199254740994e+15"
        );
        assert_eq!(description(0.00009999), "9.999e-05");
        assert_eq!(description(-1e16), "-1e+16");
        assert_eq!(description(8.5e15), "8500000000000000.0");
    }

    #[test]
    fn numbers_parse_as_swift_parses_them() {
        let cases: &[(&str, Option<u64>, Option<i64>)] = &[
            (" 5", None, None),
            ("5 ", None, None),
            ("+5", Some(4617315517961601024), Some(5)),
            ("-5", Some(13840687554816376832), Some(-5)),
            ("1e3", Some(4652007308841189376), None),
            ("0x10", Some(4625196817309499392), None),
            ("0x1p-1074", Some(1), None),
            ("0x0p2000", Some(0), None),
            ("0x1p3", Some(4620693217682128896), None),
            ("inf", Some(9218868437227405312), None),
            ("Infinity", Some(9218868437227405312), None),
            ("-INF", Some(18442240474082181120), None),
            ("1_000", None, None),
            (".5", Some(4602678819172646912), None),
            ("5.", Some(4617315517961601024), None),
            ("1e", None, None),
            ("", None, None),
            ("00012", Some(4622945017495814144), Some(12)),
            ("9223372036854775808", Some(4890909195324358656), None),
            (
                "-9223372036854775808",
                Some(14114281232179134464),
                Some(i64::MIN),
            ),
            ("1e400", Some(9218868437227405312), None),
            ("1e-400", Some(0), None),
            ("0b101", None, None),
            ("  ", None, None),
            ("+-5", None, None),
        ];
        for (text, double, int) in cases {
            assert_eq!(parse_double(text).map(f64::to_bits), *double, "{text:?}");
            assert_eq!(parse_int(text), *int, "{text:?}");
        }
        assert!(parse_double("nan").unwrap().is_nan());
        assert!(parse_double("NaN").unwrap().is_nan());
    }
}
