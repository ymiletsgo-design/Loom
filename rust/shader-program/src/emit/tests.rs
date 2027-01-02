use super::*;
use Expr::*;

#[test]
fn shared_emitter_edge_cases() {
    let ints = Type::vector(Scalar::Int, 2);
    let mut x = Expr::Intrinsic(crate::Intrinsic::Mod, vec![Float(1.5), Float(0.5)]);
    x = Expr::Intrinsic(crate::Intrinsic::Fmod, vec![x, Float(0.25)]);
    for k in [crate::Intrinsic::Round, crate::Intrinsic::Rsqrt, crate::Intrinsic::Degrees, crate::Intrinsic::Radians] {
        x = Expr::Intrinsic(k, vec![x])
    }
    let y = Convert(Scalar::Float, Box::new(Call(0, vec![Int(i32::MIN)])));
    let z = Expr::Intrinsic(
        crate::Intrinsic::Dfdx,
        vec![Expr::Intrinsic(crate::Intrinsic::Dfdy, vec![Input(crate::Input::Scale)])],
    );
    let w = Swizzle(
        Box::new(Sample(Image::Input0, Box::new(Input(crate::Input::Position)), Some(Box::new(Float(1.))))),
        vec![0],
    );
    let mut body = vec![
        Stmt::Assign(1, vec![], Construct(Type::matrix(2), vec![Float(1.)])),
        Stmt::Assign(
            1,
            vec![PathStep::Index(Int(0)), PathStep::Swizzle(vec![1, 0])],
            Construct(Type::FLOAT2, vec![Float(2.), Float(3.)]),
        ),
        Stmt::Assign(
            2,
            vec![],
            Binary(
                crate::Binary::ShiftLeft,
                Box::new(Construct(ints, vec![Int(1), Int(2)])),
                Box::new(Construct(ints, vec![Int(3), Int(4)])),
            ),
        ),
    ];
    for (lane, e) in [x, y, z, w].into_iter().enumerate() {
        body.push(Stmt::Assign(0, vec![PathStep::Swizzle(vec![lane as u8])], e))
    }
    body.push(Stmt::Result(Some(Local(0))));
    let p = Program {
        kind: Kind::Fill,
        globals: vec![Type::FLOAT, Type { count: 2, ..Type::FLOAT }],
        global_values: vec![vec![Float(1e-5)], vec![Float(2.), Float(3.25)]],
        functions: vec![
            Function {
                parameters: 1,
                locals: vec![Type::INT, Type::BOOL, Type { count: 3, ..Type::FLOAT }],
                returns: Type::INT,
                body: vec![
                    Stmt::Assign(1, vec![], Bool(true)),
                    Stmt::Assign(2, vec![PathStep::Index(Uint(1))], Float(4.)),
                    Stmt::Assign(2, vec![PathStep::Index(Local(0))], Float(5.)),
                    Stmt::Branch(Local(1), vec![Stmt::Result(None)], vec![]),
                    Stmt::Result(Some(Binary(crate::Binary::Divide, Box::new(Int(i32::MIN)), Box::new(Local(0))))),
                ],
            },
            Function { parameters: 0, locals: vec![Type::FLOAT4, Type::matrix(2), ints], returns: Type::FLOAT4, body },
        ],
    };
    assert!(p.validate().is_err());
    assert!(Machine::<8>::new(&p).is_err());
    assert_eq!(p.metal_source("edge").unwrap(), include_str!("../../tests/fixtures/edge.metal"));
    assert_eq!(p.wgsl_source().unwrap(), include_str!("../../tests/fixtures/edge.wgsl"));
    assert_eq!(
        Emitter::new(&p, Target::Metal("edge")).module().unwrap(),
        include_str!("../../tests/fixtures/edge.metal")
    );
    assert_eq!(Emitter::new(&p, Target::Wgsl).module().unwrap(), include_str!("../../tests/fixtures/edge.wgsl"));
}

fn fill(x: Expr) -> Program {
    Program {
        kind: Kind::Fill,
        globals: vec![],
        global_values: vec![],
        functions: vec![Function {
            parameters: 0,
            locals: vec![],
            returns: Type::FLOAT4,
            body: vec![Stmt::Result(Some(Construct(Type::FLOAT4, vec![x])))],
        }],
    }
}

#[test]
fn names_and_float_spelling() {
    let p = fill(Float(-0.));
    for name in ["", "3d", "a;", "a\n", "аб", "a-b", &"a".repeat(65)] {
        assert!(p.metal_source(name).is_err())
    }
    assert!(p.metal_source(&"_".repeat(64)).unwrap().contains("half4(float4(-0.0f))"));
    assert_eq!(expr::float(0.0001), "0.0001f");
    assert_eq!(expr::float(1e-5), "1e-05f");
    assert_eq!(expr::float(16777216.), "16777216.0f");
    assert_eq!(expr::float(16777218.), "1.6777218e+07f");
    assert_eq!(expr::float(f32::from_bits(1)), "1e-45f");
    assert_eq!(expr::float(0.0), "0.0f");
    assert_eq!(expr::float(-0.0), "-0.0f");
    assert_eq!(expr::float(-16777216.), "-16777216.0f");
    assert_eq!(expr::float(-16777218.), "-1.6777218e+07f");
    assert_eq!(expr::float(42.0), "42.0f");
    assert_eq!(expr::float(-12345.0), "-12345.0f");
    assert_eq!(expr::float(f32::INFINITY), "inf.0f");
    assert_eq!(expr::float(f32::NEG_INFINITY), "-inf.0f");
    assert_eq!(expr::float(f32::NAN), "nan.0f");
    assert_eq!(expr::float(-f32::NAN), "nan.0f");
    assert_eq!(expr::float(f32::from_bits(0xca48d5f5)), "-3290493.2f");
}

#[test]
fn input_field_names_emit_without_drift() {
    let instance = Program {
        kind: Kind::Instance,
        globals: vec![],
        global_values: vec![],
        functions: vec![Function {
            parameters: 0,
            locals: vec![],
            returns: Type::FLOAT4,
            body: vec![Stmt::Result(Some(Construct(
                Type::FLOAT4,
                vec![Input(crate::Input::InstanceUv), Input(crate::Input::InstanceCellUv)],
            )))],
        }],
    };
    let metal = instance.metal_source("inst").unwrap();
    let wgsl = instance.wgsl_source().unwrap();
    assert!(metal.contains("instance.uv, instance.cellUV"), "{metal}");
    assert!(wgsl.contains("loom_instance.uv, loom_instance.cellUV"), "{wgsl}");
}

#[test]
fn bounded_emission_of_repeated_operands() {
    let mut x = Float(1.);
    for _ in 0..32 {
        x = Expr::Intrinsic(crate::Intrinsic::Round, vec![x])
    }
    let p = fill(x);
    assert!(p.metal_source("s").unwrap().len() < 500);
    assert_eq!(p.wgsl_source().unwrap_err(), "shader source is too large");
}

#[test]
fn loop_bounds_spell_i32_min_safely() {
    let loop_program = |start, count, step| Program {
        kind: Kind::Fill,
        globals: vec![],
        global_values: vec![],
        functions: vec![Function {
            parameters: 0,
            locals: vec![Type::INT],
            returns: Type::FLOAT4,
            body: vec![
                Stmt::Loop { slot: 0, start, count, step, body: vec![] },
                Stmt::Result(Some(Construct(
                    Type::FLOAT4,
                    vec![Convert(Scalar::Float, Box::new(Local(0)))],
                ))),
            ],
        }],
    };
    let min_start = loop_program(i32::MIN, 1, 1);
    assert!(min_start.validate().is_ok());
    let wgsl_start = min_start.wgsl_source().unwrap();
    assert!(!wgsl_start.contains("-2147483648i"), "{wgsl_start}");
    assert!(wgsl_start.contains("v0 = i32(i32(-2147483648) + lk0 * 1i);"), "{wgsl_start}");
    let metal_start = min_start.metal_source("loopmin").unwrap();
    assert!(!metal_start.contains("-2147483648"), "{metal_start}");
    assert!(metal_start.contains("v0 = int((-2147483647 - 1) + lk0 * 1);"), "{metal_start}");

    let min_step = loop_program(0, 1, i32::MIN);
    assert!(min_step.validate().is_ok());
    let wgsl_step = min_step.wgsl_source().unwrap();
    assert!(!wgsl_step.contains("-2147483648i"), "{wgsl_step}");
    assert!(wgsl_step.contains("v0 = i32(0i + lk0 * i32(-2147483648));"), "{wgsl_step}");
    let metal_step = min_step.metal_source("loopmin").unwrap();
    assert!(!metal_step.contains("-2147483648"), "{metal_step}");
    assert!(metal_step.contains("v0 = int(0 + lk0 * (-2147483647 - 1));"), "{metal_step}");

    let ordinary = loop_program(-5, 3, -2);
    assert!(ordinary.validate().is_ok());
    assert!(ordinary.wgsl_source().unwrap().contains("v0 = i32(-5i + lk0 * -2i);"));
    assert!(ordinary.metal_source("loopok").unwrap().contains("v0 = int(-5 + lk0 * -2);"));
}
