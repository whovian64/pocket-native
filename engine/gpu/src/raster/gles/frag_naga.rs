//! Direct Naga IR builder for PICA200 fragment shaders (Vulkan fast path).
//!
//! Bypasses `naga::front::glsl::Frontend::parse` (~70% of cold shader
//! translation time on low-power ARM CPUs) by constructing a validated
//! `naga::Module` directly from `(constants, writes_depth, lighting)` for
//! non-dynamic fragment shaders: unlit and full PICA fragment lighting
//! (bump mapping, shadow unit, all 7 LUTs, distance/spotlight attenuation,
//! geometric factors, Fresnel), 2D textures with BORDER/APART/projected and
//! shadow-map lookup, all 6 TEV combiner stages, alpha test, fog, and
//! NO_COLOR/NO_ALPHA outputs.
//!
//! Rare or specialized paths (`dynamic`, `writes_depth`, `shadow_write`,
//! `proctex`, `cube`) return `None` so the caller falls back cleanly to the
//! GLSL frontend.

use std::num::NonZeroU32;

use naga::{
    AddressSpace, ArraySize, BinaryOperator, Binding, Block, BuiltIn, Expression, Function,
    FunctionArgument, FunctionResult, GlobalVariable, Handle, ImageClass, ImageDimension,
    Interpolation, Literal, LocalVariable, MathFunction, MemoryDecorations, Module, Range,
    ResourceBinding, SampleLevel, Sampling, Scalar, ShaderStage, Span, Statement, StorageAccess,
    StructMember, SwizzleComponent, Type, TypeInner, UnaryOperator, VectorSize,
};

use super::{CUBE, FRAGMENT_CONSTANTS, PROJECTED, SHADOW, SHADOW_WRITE};

const DISTRIBUTION0: u32 = 0;
const DISTRIBUTION1: u32 = 1;
const FRESNEL: u32 = 3;
const REFLECT_BLUE: u32 = 4;
const REFLECT_GREEN: u32 = 5;
const REFLECT_RED: u32 = 6;
const SPOTLIGHT: u32 = 8;
const DISTANCE: u32 = 16;

const PROCTEX_MAPS: u32 = 24 * 256;
const PROCTEX_COLORS: u32 = PROCTEX_MAPS + 3 * 128;
const PROCTEX_STEPS: u32 = PROCTEX_COLORS + 2 * 256;
const FOG_TABLE: u32 = PROCTEX_STEPS + 2 * 256;

/// Result of building a direct Naga IR fragment module.
pub(super) struct DirectFrag {
    pub(super) module: Module,
    /// When `ZAKURO_FAST=1` (HALF) is active on an unlit shader, the input
    /// locations that must remain full-precision in `vulkan::relaxed()`.
    pub(super) half_full_locs: Option<Vec<u32>>,
}

#[derive(Clone, Copy, Default)]
struct VaryingUse {
    color: bool,
    tc01: bool,
    tc2: bool,
    quat: bool,
    view: bool,
    frag_coord: bool,
}

struct Builder {
    module: Module,
    func: Function,
    t_f32: Handle<Type>,
    t_vec2: Handle<Type>,
    t_vec3: Handle<Type>,
    t_vec4: Handle<Type>,
    t_ivec2: Handle<Type>,
    g_draw: Handle<GlobalVariable>,
    push_constants: bool,
    g_tables: Option<Handle<GlobalVariable>>,
    g_tex: [Option<(Handle<GlobalVariable>, Handle<GlobalVariable>)>; 3],
    g_alpha: [Option<(Handle<GlobalVariable>, Handle<GlobalVariable>)>; 3],
    arg_color: Option<Handle<Expression>>,
    arg_tc01: Option<Handle<Expression>>,
    arg_tc2: Option<Handle<Expression>>,
    arg_quat: Option<Handle<Expression>>,
    arg_view: Option<Handle<Expression>>,
    arg_frag_coord: Option<Handle<Expression>>,
}

impl Builder {
    fn new(
        vuse: VaryingUse,
        need_tables_ssbo: bool,
        unit_on: [bool; 3],
        apart_on: [bool; 3],
        push_constants: bool,
    ) -> Self {
        let mut module = Module::default();
        let mut add_ty = |name: Option<&str>, inner: TypeInner| -> Handle<Type> {
            module.types.insert(Type { name: name.map(str::to_owned), inner }, Span::UNDEFINED)
        };

        let t_f32 = add_ty(None, TypeInner::Scalar(Scalar::F32));
        let t_vec2 = add_ty(None, TypeInner::Vector { size: VectorSize::Bi, scalar: Scalar::F32 });
        let t_vec3 = add_ty(None, TypeInner::Vector { size: VectorSize::Tri, scalar: Scalar::F32 });
        let t_vec4 = add_ty(None, TypeInner::Vector { size: VectorSize::Quad, scalar: Scalar::F32 });
        let t_uvec4 = add_ty(None, TypeInner::Vector { size: VectorSize::Quad, scalar: Scalar::U32 });
        let t_ivec2 = add_ty(None, TypeInner::Vector { size: VectorSize::Bi, scalar: Scalar::I32 });
        let t_tex2d = add_ty(
            None,
            TypeInner::Image {
                dim: ImageDimension::D2,
                arrayed: false,
                class: ImageClass::Sampled { kind: naga::ScalarKind::Float, multi: false },
            },
        );
        let t_sampler = add_ty(None, TypeInner::Sampler { comparison: false });

        let arr = |types: &mut naga::UniqueArena<Type>, base: Handle<Type>, n: u32, stride: u32| -> Handle<Type> {
            types.insert(
                Type {
                    name: None,
                    inner: TypeInner::Array {
                        base,
                        size: ArraySize::Constant(NonZeroU32::new(n).unwrap()),
                        stride,
                    },
                },
                Span::UNDEFINED,
            )
        };

        let t_uvec4_12 = arr(&mut module.types, t_uvec4, 12, 16);
        let t_uvec4_3 = arr(&mut module.types, t_uvec4, 3, 16);
        let t_uvec4_7 = arr(&mut module.types, t_uvec4, 7, 16);
        let t_uvec4_2 = arr(&mut module.types, t_uvec4, 2, 16);
        let t_vec4_7 = arr(&mut module.types, t_vec4, 7, 16);

        let t_light = module.types.insert(
            Type {
                name: Some("Light".into()),
                inner: TypeInner::Struct {
                    members: vec![
                        StructMember { name: Some("specular0".into()), ty: t_vec4, binding: None, offset: 0 },
                        StructMember { name: Some("specular1".into()), ty: t_vec4, binding: None, offset: 16 },
                        StructMember { name: Some("diffuse".into()), ty: t_vec4, binding: None, offset: 32 },
                        StructMember { name: Some("ambient".into()), ty: t_vec4, binding: None, offset: 48 },
                        StructMember { name: Some("position".into()), ty: t_vec4, binding: None, offset: 64 },
                        StructMember { name: Some("direction".into()), ty: t_vec4, binding: None, offset: 80 },
                        StructMember { name: Some("spot".into()), ty: t_vec4, binding: None, offset: 96 },
                        StructMember { name: Some("distance".into()), ty: t_vec4, binding: None, offset: 112 },
                        StructMember { name: Some("flags".into()), ty: t_uvec4, binding: None, offset: 128 },
                    ],
                    span: 144,
                },
            },
            Span::UNDEFINED,
        );
        let t_lights_8 = arr(&mut module.types, t_light, 8, 144);

        // Draw UBO / push-constant block (std140, matches shaders/raster.frag)
        // Member indices (shifted +1 when push_constants == true):
        //  0: tev[12]        (0)
        //  1: misc           (192)
        //  2: units[3]       (208)
        //  3: flags          (256)
        //  4: light_config   (272)
        //  5: light_flags    (288)
        //  6: lookups[7]     (304)
        //  7: global_ambient (416)
        //  8: lights[8]      (432)
        //  9: proctex[2]     (1584)
        // 10: colors[7]      (1616)
        // 11: reference      (1728)
        // 12: fog            (1744)
        let base_off = if push_constants { crate::raster::vulkan::DRAW_AT } else { 0 };
        let mut draw_members = Vec::with_capacity(14);
        if push_constants {
            let t_vp = arr(&mut module.types, t_uvec4, crate::raster::vulkan::DRAW_AT / 16, 16);
            draw_members.push(StructMember {
                name: Some("vertex_program".into()),
                ty: t_vp,
                binding: None,
                offset: 0,
            });
        }
        draw_members.extend([
            StructMember { name: Some("tev".into()), ty: t_uvec4_12, binding: None, offset: base_off },
            StructMember { name: Some("misc".into()), ty: t_uvec4, binding: None, offset: base_off + 192 },
            StructMember { name: Some("units".into()), ty: t_uvec4_3, binding: None, offset: base_off + 208 },
            StructMember { name: Some("flags".into()), ty: t_uvec4, binding: None, offset: base_off + 256 },
            StructMember { name: Some("light_config".into()), ty: t_uvec4, binding: None, offset: base_off + 272 },
            StructMember { name: Some("light_flags".into()), ty: t_uvec4, binding: None, offset: base_off + 288 },
            StructMember { name: Some("lookups".into()), ty: t_uvec4_7, binding: None, offset: base_off + 304 },
            StructMember { name: Some("global_ambient".into()), ty: t_vec4, binding: None, offset: base_off + 416 },
            StructMember { name: Some("lights".into()), ty: t_lights_8, binding: None, offset: base_off + 432 },
            StructMember { name: Some("proctex".into()), ty: t_uvec4_2, binding: None, offset: base_off + 1584 },
            StructMember { name: Some("colors".into()), ty: t_vec4_7, binding: None, offset: base_off + 1616 },
            StructMember { name: Some("reference".into()), ty: t_vec4, binding: None, offset: base_off + 1728 },
            StructMember { name: Some("fog".into()), ty: t_uvec4, binding: None, offset: base_off + 1744 },
        ]);
        let t_draw = module.types.insert(
            Type {
                name: Some("Draw".into()),
                inner: TypeInner::Struct { members: draw_members, span: base_off + 1760 },
            },
            Span::UNDEFINED,
        );

        let g_draw = module.global_variables.append(
            GlobalVariable {
                name: Some("draw".into()),
                space: if push_constants { AddressSpace::Immediate } else { AddressSpace::Uniform },
                binding: if push_constants { None } else { Some(ResourceBinding { group: 0, binding: 8 }) },
                ty: t_draw,
                init: None,
                memory_decorations: MemoryDecorations::empty(),
            },
            Span::UNDEFINED,
        );

        let g_tables = if need_tables_ssbo {
            let t_vec2_dyn = module.types.insert(
                Type {
                    name: None,
                    inner: TypeInner::Array { base: t_vec2, size: ArraySize::Dynamic, stride: 8 },
                },
                Span::UNDEFINED,
            );
            let t_tables = module.types.insert(
                Type {
                    name: Some("Tables".into()),
                    inner: TypeInner::Struct {
                        members: vec![StructMember {
                            name: Some("tables".into()),
                            ty: t_vec2_dyn,
                            binding: None,
                            offset: 0,
                        }],
                        span: 8,
                    },
                },
                Span::UNDEFINED,
            );
            Some(module.global_variables.append(
                GlobalVariable {
                    name: Some("tables_buf".into()),
                    space: AddressSpace::Storage { access: StorageAccess::LOAD },
                    binding: Some(ResourceBinding { group: 0, binding: 9 }),
                    ty: t_tables,
                    init: None,
                    memory_decorations: MemoryDecorations::empty(),
                },
                Span::UNDEFINED,
            ))
        } else {
            None
        };

        let mut add_tex_pair = |tex_bind: u32, samp_bind: u32| {
            let gt = module.global_variables.append(
                GlobalVariable {
                    name: None,
                    space: AddressSpace::Handle,
                    binding: Some(ResourceBinding { group: 0, binding: tex_bind }),
                    ty: t_tex2d,
                    init: None,
                    memory_decorations: MemoryDecorations::empty(),
                },
                Span::UNDEFINED,
            );
            let gs = module.global_variables.append(
                GlobalVariable {
                    name: None,
                    space: AddressSpace::Handle,
                    binding: Some(ResourceBinding { group: 0, binding: samp_bind }),
                    ty: t_sampler,
                    init: None,
                    memory_decorations: MemoryDecorations::empty(),
                },
                Span::UNDEFINED,
            );
            (gt, gs)
        };

        let mut g_tex = [None; 3];
        let mut g_alpha = [None; 3];
        for n in 0..3 {
            if unit_on[n] {
                g_tex[n] = Some(add_tex_pair(n as u32, n as u32 + 16));
                if apart_on[n] {
                    g_alpha[n] = Some(add_tex_pair(n as u32 + 3, n as u32 + 19));
                }
            }
        }

        let mut func = Function {
            name: Some("main".into()),
            result: Some(FunctionResult {
                ty: t_vec4,
                binding: Some(Binding::Location {
                    location: 0,
                    interpolation: None,
                    sampling: None,
                    blend_src: None,
                    per_primitive: false,
                }),
            }),
            ..Function::default()
        };

        let loc = |location: u32| {
            Some(Binding::Location {
                location,
                interpolation: Some(Interpolation::Perspective),
                sampling: Some(Sampling::Center),
                blend_src: None,
                per_primitive: false,
            })
        };

        let mut add_arg = |ty: Handle<Type>, binding: Option<Binding>| -> Handle<Expression> {
            let idx = func.arguments.len() as u32;
            func.arguments.push(FunctionArgument { name: None, ty, binding });
            func.expressions.append(Expression::FunctionArgument(idx), Span::UNDEFINED)
        };

        let arg_color = vuse.color.then(|| add_arg(t_vec4, loc(0)));
        let arg_tc01 = vuse.tc01.then(|| add_arg(t_vec4, loc(1)));
        let arg_tc2 = vuse.tc2.then(|| add_arg(t_vec2, loc(2)));
        let arg_quat = vuse.quat.then(|| add_arg(t_vec4, loc(4)));
        let arg_view = vuse.view.then(|| add_arg(t_vec4, loc(5)));
        let arg_frag_coord = vuse
            .frag_coord
            .then(|| add_arg(t_vec4, Some(Binding::BuiltIn(BuiltIn::Position { invariant: false }))));

        Self {
            module,
            func,
            t_f32,
            t_vec2,
            t_vec3,
            t_vec4,
            t_ivec2,
            g_draw,
            push_constants,
            g_tables,
            g_tex,
            g_alpha,
            arg_color,
            arg_tc01,
            arg_tc2,
            arg_quat,
            arg_view,
            arg_frag_coord,
        }
    }

    fn lit_f32(&mut self, v: f32) -> Handle<Expression> {
        self.func.expressions.append(Expression::Literal(Literal::F32(v)), Span::UNDEFINED)
    }
    fn lit_u32(&mut self, v: u32) -> Handle<Expression> {
        self.func.expressions.append(Expression::Literal(Literal::U32(v)), Span::UNDEFINED)
    }
    fn lit_i32(&mut self, v: i32) -> Handle<Expression> {
        self.func.expressions.append(Expression::Literal(Literal::I32(v)), Span::UNDEFINED)
    }
    fn zero(&mut self, ty: Handle<Type>) -> Handle<Expression> {
        self.func.expressions.append(Expression::ZeroValue(ty), Span::UNDEFINED)
    }
    fn global_expr(&mut self, gv: Handle<GlobalVariable>) -> Handle<Expression> {
        self.func.expressions.append(Expression::GlobalVariable(gv), Span::UNDEFINED)
    }
    fn local(&mut self, ty: Handle<Type>) -> Handle<Expression> {
        let lv = self.func.local_variables.append(LocalVariable { name: None, ty, init: None }, Span::UNDEFINED);
        self.func.expressions.append(Expression::LocalVariable(lv), Span::UNDEFINED)
    }

    fn emit(&mut self, block: &mut Block, expr: Expression) -> Handle<Expression> {
        let h = self.func.expressions.append(expr, Span::UNDEFINED);
        block.push(Statement::Emit(Range::new_from_bounds(h, h)), Span::UNDEFINED);
        h
    }
    fn load(&mut self, b: &mut Block, ptr: Handle<Expression>) -> Handle<Expression> {
        self.emit(b, Expression::Load { pointer: ptr })
    }
    fn store(&mut self, b: &mut Block, ptr: Handle<Expression>, value: Handle<Expression>) {
        b.push(Statement::Store { pointer: ptr, value }, Span::UNDEFINED);
    }
    fn access_idx(&mut self, b: &mut Block, base: Handle<Expression>, index: u32) -> Handle<Expression> {
        self.emit(b, Expression::AccessIndex { base, index })
    }
    fn access(&mut self, b: &mut Block, base: Handle<Expression>, index: Handle<Expression>) -> Handle<Expression> {
        self.emit(b, Expression::Access { base, index })
    }
    fn bin(&mut self, b: &mut Block, op: BinaryOperator, left: Handle<Expression>, right: Handle<Expression>) -> Handle<Expression> {
        self.emit(b, Expression::Binary { op, left, right })
    }
    fn unary(&mut self, b: &mut Block, op: UnaryOperator, expr: Handle<Expression>) -> Handle<Expression> {
        self.emit(b, Expression::Unary { op, expr })
    }
    fn select(&mut self, b: &mut Block, cond: Handle<Expression>, accept: Handle<Expression>, reject: Handle<Expression>) -> Handle<Expression> {
        self.emit(b, Expression::Select { condition: cond, accept, reject })
    }
    fn splat(&mut self, b: &mut Block, size: VectorSize, value: Handle<Expression>) -> Handle<Expression> {
        self.emit(b, Expression::Splat { size, value })
    }
    fn compose(&mut self, b: &mut Block, ty: Handle<Type>, components: Vec<Handle<Expression>>) -> Handle<Expression> {
        self.emit(b, Expression::Compose { ty, components })
    }
    fn swiz(&mut self, b: &mut Block, vec: Handle<Expression>, size: VectorSize, pattern: [SwizzleComponent; 4]) -> Handle<Expression> {
        self.emit(b, Expression::Swizzle { size, vector: vec, pattern })
    }
    fn rgb(&mut self, b: &mut Block, v: Handle<Expression>) -> Handle<Expression> {
        use SwizzleComponent::*;
        self.swiz(b, v, VectorSize::Tri, [X, Y, Z, X])
    }
    fn xy(&mut self, b: &mut Block, v: Handle<Expression>) -> Handle<Expression> {
        use SwizzleComponent::*;
        self.swiz(b, v, VectorSize::Bi, [X, Y, X, X])
    }
    fn comp(&mut self, b: &mut Block, v: Handle<Expression>, idx: u32) -> Handle<Expression> {
        self.access_idx(b, v, idx)
    }
    fn as_f32(&mut self, b: &mut Block, expr: Handle<Expression>) -> Handle<Expression> {
        self.emit(b, Expression::As { expr, kind: naga::ScalarKind::Float, convert: Some(4) })
    }
    fn bitcast_f32(&mut self, b: &mut Block, expr: Handle<Expression>) -> Handle<Expression> {
        self.emit(b, Expression::As { expr, kind: naga::ScalarKind::Float, convert: None })
    }
    fn as_u32(&mut self, b: &mut Block, expr: Handle<Expression>) -> Handle<Expression> {
        self.emit(b, Expression::As { expr, kind: naga::ScalarKind::Uint, convert: Some(4) })
    }
    fn as_i32(&mut self, b: &mut Block, expr: Handle<Expression>) -> Handle<Expression> {
        self.emit(b, Expression::As { expr, kind: naga::ScalarKind::Sint, convert: Some(4) })
    }
    fn math1(&mut self, b: &mut Block, fun: MathFunction, arg: Handle<Expression>) -> Handle<Expression> {
        self.emit(b, Expression::Math { fun, arg, arg1: None, arg2: None, arg3: None })
    }
    fn math2(&mut self, b: &mut Block, fun: MathFunction, arg: Handle<Expression>, arg1: Handle<Expression>) -> Handle<Expression> {
        self.emit(b, Expression::Math { fun, arg, arg1: Some(arg1), arg2: None, arg3: None })
    }
    fn math3(&mut self, b: &mut Block, fun: MathFunction, arg: Handle<Expression>, arg1: Handle<Expression>, arg2: Handle<Expression>) -> Handle<Expression> {
        self.emit(b, Expression::Math { fun, arg, arg1: Some(arg1), arg2: Some(arg2), arg3: None })
    }
    fn clamp01_scalar(&mut self, b: &mut Block, x: Handle<Expression>) -> Handle<Expression> {
        let z = self.lit_f32(0.0);
        let o = self.lit_f32(1.0);
        self.math3(b, MathFunction::Clamp, x, z, o)
    }
    fn clamp01_vec(&mut self, b: &mut Block, x: Handle<Expression>, size: VectorSize) -> Handle<Expression> {
        let zf = self.lit_f32(0.0);
        let of = self.lit_f32(1.0);
        let z = self.splat(b, size, zf);
        let o = self.splat(b, size, of);
        self.math3(b, MathFunction::Clamp, x, z, o)
    }
    fn vec3_f(&mut self, b: &mut Block, v: f32) -> Handle<Expression> {
        let s = self.lit_f32(v);
        self.splat(b, VectorSize::Tri, s)
    }
    fn vec2_f(&mut self, b: &mut Block, v: f32) -> Handle<Expression> {
        let s = self.lit_f32(v);
        self.splat(b, VectorSize::Bi, s)
    }
    fn draw_member_ptr(&mut self, b: &mut Block, member: u32) -> Handle<Expression> {
        let d = self.global_expr(self.g_draw);
        self.access_idx(b, d, member + u32::from(self.push_constants))
    }
    fn draw_member_load(&mut self, b: &mut Block, member: u32) -> Handle<Expression> {
        let p = self.draw_member_ptr(b, member);
        self.load(b, p)
    }

    // rotate(q, v) = v + 2.0 * cross(q.xyz, cross(q.xyz, v) + v * q.w)
    fn rotate(&mut self, b: &mut Block, q: Handle<Expression>, v: Handle<Expression>) -> Handle<Expression> {
        let qxyz = self.rgb(b, q);
        let qw = self.comp(b, q, 3);
        let inner = self.math2(b, MathFunction::Cross, qxyz, v);
        let vqw = self.bin(b, BinaryOperator::Multiply, v, qw);
        let sum = self.bin(b, BinaryOperator::Add, inner, vqw);
        let cr = self.math2(b, MathFunction::Cross, qxyz, sum);
        let f2 = self.lit_f32(2.0);
        let cr2 = self.bin(b, BinaryOperator::Multiply, f2, cr);
        self.bin(b, BinaryOperator::Add, v, cr2)
    }

    // lookup(table, entry, delta) = tables[table * 256u + entry].x + tables[...].y * delta
    fn table_lookup(&mut self, b: &mut Block, table: u32, entry: Handle<Expression>, delta: Handle<Expression>) -> Handle<Expression> {
        let base = self.lit_u32(table * 256);
        let idx = self.bin(b, BinaryOperator::Add, base, entry);
        let tg = self.global_expr(self.g_tables.expect("Tables SSBO"));
        let tarr = self.access_idx(b, tg, 0);
        let ptr = self.access(b, tarr, idx);
        let val = self.load(b, ptr);
        let vx = self.comp(b, val, 0);
        let vy = self.comp(b, val, 1);
        let prod = self.bin(b, BinaryOperator::Multiply, vy, delta);
        self.bin(b, BinaryOperator::Add, vx, prod)
    }

    // quantize(vec4) = floor(clamp(v, 0.0, 1.0) * 255.0) / 255.0
    fn quantize_vec4(&mut self, b: &mut Block, v: Handle<Expression>) -> Handle<Expression> {
        let c = self.clamp01_vec(b, v, VectorSize::Quad);
        let f255 = self.lit_f32(255.0);
        let s = self.bin(b, BinaryOperator::Multiply, c, f255);
        let fl = self.math1(b, MathFunction::Floor, s);
        let d255 = self.splat(b, VectorSize::Quad, f255);
        self.bin(b, BinaryOperator::Divide, fl, d255)
    }

    fn finish(mut self, body: Block) -> Module {
        self.func.body = body;
        self.module.entry_points.push(naga::EntryPoint {
            name: "main".into(),
            stage: ShaderStage::Fragment,
            early_depth_test: None,
            workgroup_size: [0, 0, 0],
            workgroup_size_overrides: None,
            function: self.func,
            mesh_info: None,
            task_payload: None,
            incoming_ray_payload: None,
        });
        self.module
    }
}

struct CombinerPlan {
    ending: u32,
    wanted: [(u32, u32, u32); 6],
    need_held: bool,
    reads_tex: u32,
    reads_frag_pri: bool,
    reads_frag_sec: bool,
}

fn plan_combiner(constants: &[u32; FRAGMENT_CONSTANTS]) -> CombinerPlan {
    let inputs = |op: u32| match op {
        0 => 1,
        4 | 8 | 9 => 3,
        _ => 2,
    };
    let update = constants[24] & 0xFF00;
    let passes = |stage: usize| {
        constants[stage] & 0x000F_000F == 0x000F_000F
            && constants[6 + stage] & 0x700F == 0
            && constants[12 + stage] & 0x000F_000F == 0
            && constants[18 + stage] == 0
    };
    let ops = |stage: usize| ((constants[12 + stage] & 0xF).min(9), ((constants[12 + stage] >> 16) & 0xF).min(9));
    let ending = if constants[27] & SHADOW_WRITE != 0 { 3 } else { !constants[27] >> 8 & 3 };
    let (mut previous, mut held, mut next) = (ending, 0u32, 0u32);
    let mut wanted = [(0u32, 0u32, 0u32); 6];
    for stage in (0..6).rev() {
        let copied = if stage < 4 { next & (update >> (8 + stage) & 1 | (update >> (12 + stage) & 1) << 1) } else { 0 };
        previous |= copied;
        next = next & !copied | held;
        wanted[stage] = (previous, std::mem::take(&mut held), copied);
        if passes(stage) {
            continue;
        }
        let ((color_op, alpha_op), written) = (ops(stage), std::mem::take(&mut previous));
        let mut read = |source: u32, part: u32| match source {
            0..=6 | 0xE => {}
            0xD => held |= part,
            _ => previous |= part,
        };
        let (source, operand) = (constants[stage], constants[6 + stage]);
        if written & 1 != 0 || written != 0 && color_op == 7 {
            (0..inputs(color_op)).for_each(|i| {
                read((source >> (i * 4)) & 0xF, if matches!((operand >> (i * 4)) & 0xF, 2 | 3) { 2 } else { 1 })
            });
        }
        if written & 2 != 0 && color_op != 7 {
            (0..inputs(alpha_op)).for_each(|i| {
                read((source >> (16 + i * 4)) & 0xF, if (operand >> (12 + i * 4)) & 0x7 < 2 { 2 } else { 1 })
            });
        }
    }
    let need_held = held != 0 || wanted.iter().any(|&(_, h, _)| h != 0);
    let mut reads_tex = 0u32;
    let mut reads_frag_pri = false;
    let mut reads_frag_sec = false;
    for (stage, &(written, _, _)) in wanted.iter().enumerate() {
        if passes(stage) || written == 0 {
            continue;
        }
        let (color_op, alpha_op) = ops(stage);
        let source = constants[stage];
        let mut note = |src: u32| match src {
            1 => reads_frag_pri = true,
            2 => reads_frag_sec = true,
            3..=6 => reads_tex |= 1 << (src - 3),
            _ => {}
        };
        if written & 1 != 0 || color_op == 7 {
            for i in 0..inputs(color_op) {
                note((source >> (i * 4)) & 0xF);
            }
        }
        if written & 2 != 0 && color_op != 7 {
            for i in 0..inputs(alpha_op) {
                note((source >> (16 + i * 4)) & 0xF);
            }
        }
    }
    CombinerPlan { ending, wanted, need_held, reads_tex, reads_frag_pri, reads_frag_sec }
}

/// Build a `naga::Module` directly for a PICA200 fragment shader.
/// Returns `None` for rare/unsupported paths so the caller falls back to GLSL.
pub(super) fn build_fragment_module(
    constants: &[u32; FRAGMENT_CONSTANTS],
    writes_depth: bool,
    lighting: &[u32],
    push_constants: bool,
) -> Option<DirectFrag> {
    let (dynamic, config) = (constants[29] != 0, constants[25]);
    if dynamic || writes_depth || (constants[27] & SHADOW_WRITE) != 0 {
        return None;
    }

    let plan = plan_combiner(constants);
    let lit = constants[26] != 0 && (plan.reads_frag_pri || plan.reads_frag_sec) && !lighting.is_empty();
    if lit && lighting.len() < 29 {
        return None;
    }
    if lit {
        let count = lighting[1] as usize;
        if count > 8 || lighting.len() < 29 + count * 2 {
            return None;
        }
    }

    let mut read = plan.reads_tex;
    if lit {
        let bump = lighting[2];
        let shadow = lighting[3];
        if (shadow & 1) != 0 {
            read |= 1 << ((shadow >> 4) & 3);
        }
        if matches!(bump & 3, 1 | 2) {
            read |= 1 << ((bump >> 4) & 3);
        }
    }

    let proctex = (config & 0x400 != 0) && (read & 8 != 0);
    if proctex {
        return None;
    }
    let unit_on = [
        (config & read & 1) != 0,
        (config & read & 2) != 0,
        (config & read & 4) != 0,
    ];
    if unit_on[0] && (config & CUBE) != 0 {
        return None;
    }
    let shadow_unit0 = unit_on[0] && (config & SHADOW) != 0;
    let apart_on = [
        unit_on[0] && !shadow_unit0 && (config & (0x100_0000 << 0)) != 0,
        unit_on[1] && (config & (0x100_0000 << 1)) != 0,
        unit_on[2] && (config & (0x100_0000 << 2)) != 0,
    ];
    let fog = (constants[24] & 7) == 5;
    let alpha_test = (constants[27] & 1) != 0;
    let no_color = (constants[27] & 0x100) != 0;
    let no_alpha = (constants[27] & 0x200) != 0;

    let projected0 = unit_on[0] && !shadow_unit0 && (config & PROJECTED) != 0;
    let unit2_uses_tc2 = unit_on[2] && (config & (1 << 13)) == 0;
    let unit2_uses_tc01 = unit_on[2] && (config & (1 << 13)) != 0;

    let vuse = VaryingUse {
        color: true,
        tc01: unit_on[0] || unit_on[1] || unit2_uses_tc01,
        tc2: unit2_uses_tc2,
        quat: lit,
        view: lit || projected0 || shadow_unit0,
        frag_coord: fog,
    };

    let mut b = Builder::new(vuse, lit || fog, unit_on, apart_on, push_constants);
    let mut body = Block::new();

    let mut tex_locals: [Option<Handle<Expression>>; 4] = [None; 4];
    for n in 0..4 {
        if (read & (1 << n)) != 0 {
            tex_locals[n] = Some(b.local(b.t_vec4));
        }
    }
    let need_fp = lit || plan.reads_frag_pri;
    let need_fs = lit || plan.reads_frag_sec;
    let fp_ptr = need_fp.then(|| {
        let z = b.zero(b.t_vec4);
        let p = b.local(b.t_vec4);
        b.store(&mut body, p, z);
        p
    });
    let fs_ptr = need_fs.then(|| {
        let z = b.zero(b.t_vec4);
        let p = b.local(b.t_vec4);
        b.store(&mut body, p, z);
        p
    });

    // ---- Texture units 0..3 ----
    for n in 0..3 {
        let Some(tex_ptr) = tex_locals[n] else { continue };
        if (config & (1 << n)) == 0 {
            let z = b.lit_f32(0.0);
            let o = b.lit_f32(1.0);
            let v = b.compose(&mut body, b.t_vec4, vec![z, z, z, o]);
            b.store(&mut body, tex_ptr, v);
            continue;
        }
        if n == 0 && shadow_unit0 {
            let (gt, _) = b.g_tex[0].unwrap();
            let img = b.global_expr(gt);
            let tc01 = b.arg_tc01.unwrap();
            let uv_init = b.xy(&mut body, tc01);
            let w = b.comp(&mut body, b.arg_view.unwrap(), 3);
            let fog_u = b.draw_member_load(&mut body, 12);
            let scfg = b.comp(&mut body, fog_u, 1);
            let u1 = b.lit_u32(1);
            let u0 = b.lit_u32(0);
            let bit0 = b.bin(&mut body, BinaryOperator::And, scfg, u1);
            let div_w = b.bin(&mut body, BinaryOperator::Equal, bit0, u0);
            let uv_ptr = b.local(b.t_vec2);
            b.store(&mut body, uv_ptr, uv_init);
            {
                let mut acc = Block::new();
                let w2 = b.splat(&mut acc, VectorSize::Bi, w);
                let d = b.bin(&mut acc, BinaryOperator::Divide, uv_init, w2);
                b.store(&mut acc, uv_ptr, d);
                body.push(Statement::If { condition: div_w, accept: acc, reject: Block::new() }, Span::UNDEFINED);
            }
            let uv = b.load(&mut body, uv_ptr);
            let lod0 = b.lit_i32(0);
            let sz_u = b.emit(&mut body, Expression::ImageQuery { image: img, query: naga::ImageQuery::Size { level: Some(lod0) } });
            let sz_i = b.as_i32(&mut body, sz_u);
            let sz_f = b.as_f32(&mut body, sz_u);
            let uvx = b.comp(&mut body, uv, 0);
            let uvy_raw = b.comp(&mut body, uv, 1);
            let uvy = if (config & 0x1_0000) != 0 {
                uvy_raw
            } else {
                let f1 = b.lit_f32(1.0);
                b.bin(&mut body, BinaryOperator::Subtract, f1, uvy_raw)
            };
            let st = b.compose(&mut body, b.t_vec2, vec![uvx, uvy]);
            let scaled = b.bin(&mut body, BinaryOperator::Multiply, sz_f, st);
            let half2 = b.vec2_f(&mut body, 0.5);
            let at = b.bin(&mut body, BinaryOperator::Subtract, scaled, half2);
            let low = b.math1(&mut body, MathFunction::Floor, at);
            let i_v = b.as_i32(&mut body, low);
            let ix = b.comp(&mut body, i_v, 0);
            let iy = b.comp(&mut body, i_v, 1);
            let szx = b.comp(&mut body, sz_i, 0);
            let szy = b.comp(&mut body, sz_i, 1);
            let im1 = b.lit_i32(-1);
            let c0 = b.bin(&mut body, BinaryOperator::Less, ix, im1);
            let c1 = b.bin(&mut body, BinaryOperator::Less, iy, im1);
            let c2 = b.bin(&mut body, BinaryOperator::GreaterEqual, ix, szx);
            let c3 = b.bin(&mut body, BinaryOperator::GreaterEqual, iy, szy);
            let oob0 = b.bin(&mut body, BinaryOperator::LogicalOr, c0, c1);
            let oob1 = b.bin(&mut body, BinaryOperator::LogicalOr, c2, c3);
            let oob = b.bin(&mut body, BinaryOperator::LogicalOr, oob0, oob1);

            let res_ptr = b.local(b.t_f32);
            let mut acc_oob = Block::new();
            let f1 = b.lit_f32(1.0);
            b.store(&mut acc_oob, res_ptr, f1);

            let mut rej_in = Block::new();
            let aw = b.math1(&mut rej_in, MathFunction::Abs, w);
            let f1 = b.lit_f32(1.0);
            let mw = b.math2(&mut rej_in, MathFunction::Min, aw, f1);
            let f24 = b.lit_f32(16777215.0);
            let zf = b.bin(&mut rej_in, BinaryOperator::Multiply, mw, f24);
            let zi = b.as_i32(&mut rej_in, zf);
            let bias_m = b.lit_u32(0xFF_FFFE);
            let bias_u = b.bin(&mut rej_in, BinaryOperator::And, scfg, bias_m);
            let bias_i = b.as_i32(&mut rej_in, bias_u);
            let zd = b.bin(&mut rej_in, BinaryOperator::Subtract, zi, bias_i);
            let i0 = b.lit_i32(0);
            let zm = b.math2(&mut rej_in, MathFunction::Max, i0, zd);
            let z_u = b.as_u32(&mut rej_in, zm);

            let f_v = b.bin(&mut rej_in, BinaryOperator::Subtract, at, low);
            let fx = b.comp(&mut rej_in, f_v, 0);
            let fy = b.comp(&mut rej_in, f_v, 1);
            let szux = b.comp(&mut rej_in, sz_u, 0);
            let szuy = b.comp(&mut rej_in, sz_u, 1);

            let eval_stex = |b: &mut Builder, blk: &mut Block, dx: i32, dy: i32| -> Handle<Expression> {
                let px = if dx == 0 { ix } else { let d = b.lit_i32(dx); b.bin(blk, BinaryOperator::Add, ix, d) };
                let py = if dy == 0 { iy } else { let d = b.lit_i32(dy); b.bin(blk, BinaryOperator::Add, iy, d) };
                let ux = b.as_u32(blk, px);
                let uy = b.as_u32(blk, py);
                let bx = b.bin(blk, BinaryOperator::GreaterEqual, ux, szux);
                let by = b.bin(blk, BinaryOperator::GreaterEqual, uy, szuy);
                let out_c = b.bin(blk, BinaryOperator::LogicalOr, bx, by);
                let out_p = b.local(b.t_f32);
                let mut a_blk = Block::new();
                let f1 = b.lit_f32(1.0);
                b.store(&mut a_blk, out_p, f1);
                let mut r_blk = Block::new();
                let coord = b.compose(&mut r_blk, b.t_ivec2, vec![px, py]);
                let lod0 = b.lit_i32(0);
                let t = b.emit(&mut r_blk, Expression::ImageLoad {
                    image: img,
                    coordinate: coord,
                    array_index: None,
                    sample: None,
                    level: Some(lod0),
                });
                let trgb = b.rgb(&mut r_blk, t);
                let f255 = b.lit_f32(255.0);
                let half3 = b.vec3_f(&mut r_blk, 0.5);
                let s0 = b.bin(&mut r_blk, BinaryOperator::Multiply, trgb, f255);
                let s1 = b.bin(&mut r_blk, BinaryOperator::Add, s0, half3);
                let bytes = b.as_u32(&mut r_blk, s1);
                let br = b.comp(&mut r_blk, bytes, 0);
                let bg = b.comp(&mut r_blk, bytes, 1);
                let bb = b.comp(&mut r_blk, bytes, 2);
                let u16_ = b.lit_u32(16);
                let u8_ = b.lit_u32(8);
                let d0 = b.bin(&mut r_blk, BinaryOperator::ShiftLeft, br, u16_);
                let d1 = b.bin(&mut r_blk, BinaryOperator::ShiftLeft, bg, u8_);
                let d01 = b.bin(&mut r_blk, BinaryOperator::InclusiveOr, d0, d1);
                let depth = b.bin(&mut r_blk, BinaryOperator::InclusiveOr, d01, bb);
                let le = b.bin(&mut r_blk, BinaryOperator::LessEqual, depth, z_u);
                let f0 = b.lit_f32(0.0);
                let ta = b.comp(&mut r_blk, t, 3);
                let sv = b.select(&mut r_blk, le, f0, ta);
                b.store(&mut r_blk, out_p, sv);
                blk.push(Statement::If { condition: out_c, accept: a_blk, reject: r_blk }, Span::UNDEFINED);
                b.load(blk, out_p)
            };

            let t00 = eval_stex(&mut b, &mut rej_in, 0, 0);
            let t10 = eval_stex(&mut b, &mut rej_in, 1, 0);
            let t01 = eval_stex(&mut b, &mut rej_in, 0, 1);
            let t11 = eval_stex(&mut b, &mut rej_in, 1, 1);
            let m0 = b.math3(&mut rej_in, MathFunction::Mix, t00, t10, fx);
            let m1 = b.math3(&mut rej_in, MathFunction::Mix, t01, t11, fx);
            let m = b.math3(&mut rej_in, MathFunction::Mix, m0, m1, fy);
            b.store(&mut rej_in, res_ptr, m);

            body.push(Statement::If { condition: oob, accept: acc_oob, reject: rej_in }, Span::UNDEFINED);
            let sv = b.load(&mut body, res_ptr);
            let s4 = b.splat(&mut body, VectorSize::Quad, sv);
            b.store(&mut body, tex_ptr, s4);
            continue;
        }

        let units_ptr = b.draw_member_ptr(&mut body, 2);
        let unit_n_ptr = b.access_idx(&mut body, units_ptr, n as u32);
        let unit_n = b.load(&mut body, unit_n_ptr);
        let uz = b.comp(&mut body, unit_n, 2);
        let uzi = b.as_i32(&mut body, uz);
        let sh16 = b.lit_u32(16);
        let shifted = b.bin(&mut body, BinaryOperator::ShiftRight, uzi, sh16);
        let sf = b.as_f32(&mut body, shifted);
        let d256 = b.lit_f32(256.0);
        let bias = b.bin(&mut body, BinaryOperator::Divide, sf, d256);

        let (sx, sy_raw) = match n {
            0 if projected0 => {
                let tc01 = b.arg_tc01.unwrap();
                let xy = b.xy(&mut body, tc01);
                let vw = b.comp(&mut body, b.arg_view.unwrap(), 3);
                let vw2 = b.splat(&mut body, VectorSize::Bi, vw);
                let uv = b.bin(&mut body, BinaryOperator::Divide, xy, vw2);
                (b.comp(&mut body, uv, 0), b.comp(&mut body, uv, 1))
            }
            0 => {
                let tc01 = b.arg_tc01.unwrap();
                (b.comp(&mut body, tc01, 0), b.comp(&mut body, tc01, 1))
            }
            2 if (config & (1 << 13)) == 0 => {
                let tc2 = b.arg_tc2.unwrap();
                (b.comp(&mut body, tc2, 0), b.comp(&mut body, tc2, 1))
            }
            _ => {
                let tc01 = b.arg_tc01.unwrap();
                (b.comp(&mut body, tc01, 2), b.comp(&mut body, tc01, 3))
            }
        };
        let sy = if (config & (0x1_0000 << n)) == 0 {
            let one = b.lit_f32(1.0);
            b.bin(&mut body, BinaryOperator::Subtract, one, sy_raw)
        } else {
            sy_raw
        };
        let st = b.compose(&mut body, b.t_vec2, vec![sx, sy]);

        let emit_sample = |b: &mut Builder, blk: &mut Block| -> Handle<Expression> {
            let (gt, gs) = b.g_tex[n].unwrap();
            let img = b.global_expr(gt);
            let smp = b.global_expr(gs);
            let s0 = b.emit(
                blk,
                Expression::ImageSample {
                    image: img,
                    sampler: smp,
                    gather: None,
                    coordinate: st,
                    array_index: None,
                    offset: None,
                    level: SampleLevel::Bias(bias),
                    depth_ref: None,
                    clamp_to_edge: false,
                },
            );
            if apart_on[n] {
                let (gat, gas) = b.g_alpha[n].unwrap();
                let aimg = b.global_expr(gat);
                let asmp = b.global_expr(gas);
                let sa = b.emit(
                    blk,
                    Expression::ImageSample {
                        image: aimg,
                        sampler: asmp,
                        gather: None,
                        coordinate: st,
                        array_index: None,
                        offset: None,
                        level: SampleLevel::Bias(bias),
                        depth_ref: None,
                        clamp_to_edge: false,
                    },
                );
                let r = b.comp(blk, s0, 0);
                let g = b.comp(blk, s0, 1);
                let bl = b.comp(blk, s0, 2);
                let a = b.comp(blk, sa, 0);
                b.compose(blk, b.t_vec4, vec![r, g, bl, a])
            } else {
                s0
            }
        };

        if (config & (0x10_0000 << n)) == 0 {
            let cfg_u = b.comp(&mut body, unit_n, 0);
            let u12 = b.lit_u32(12);
            let u8_ = b.lit_u32(8);
            let u3 = b.lit_u32(3);
            let u1 = b.lit_u32(1);
            let f0 = b.lit_f32(0.0);
            let f1 = b.lit_f32(1.0);
            let ws0 = b.bin(&mut body, BinaryOperator::ShiftRight, cfg_u, u12);
            let ws1 = b.bin(&mut body, BinaryOperator::And, ws0, u3);
            let ws_eq = b.bin(&mut body, BinaryOperator::Equal, ws1, u1);
            let sx_lt = b.bin(&mut body, BinaryOperator::Less, sx, f0);
            let sx_ge = b.bin(&mut body, BinaryOperator::GreaterEqual, sx, f1);
            let sx_out = b.bin(&mut body, BinaryOperator::LogicalOr, sx_lt, sx_ge);
            let bs = b.bin(&mut body, BinaryOperator::LogicalAnd, ws_eq, sx_out);

            let wt0 = b.bin(&mut body, BinaryOperator::ShiftRight, cfg_u, u8_);
            let wt1 = b.bin(&mut body, BinaryOperator::And, wt0, u3);
            let wt_eq = b.bin(&mut body, BinaryOperator::Equal, wt1, u1);
            let sy_lt = b.bin(&mut body, BinaryOperator::Less, sy, f0);
            let sy_ge = b.bin(&mut body, BinaryOperator::GreaterEqual, sy, f1);
            let sy_out = b.bin(&mut body, BinaryOperator::LogicalOr, sy_lt, sy_ge);
            let bt = b.bin(&mut body, BinaryOperator::LogicalAnd, wt_eq, sy_out);

            let is_out = b.bin(&mut body, BinaryOperator::LogicalOr, bs, bt);

            let mut accept = Block::new();
            let uy = b.comp(&mut accept, unit_n, 1);
            let unpacked = b.math1(&mut accept, MathFunction::Unpack4x8unorm, uy);
            b.store(&mut accept, tex_ptr, unpacked);

            let mut reject = Block::new();
            let sampled = emit_sample(&mut b, &mut reject);
            b.store(&mut reject, tex_ptr, sampled);

            body.push(Statement::If { condition: is_out, accept, reject }, Span::UNDEFINED);
        } else {
            let sampled = emit_sample(&mut b, &mut body);
            b.store(&mut body, tex_ptr, sampled);
        }
    }
    if let Some(tex3_ptr) = tex_locals[3] {
        let z = b.lit_f32(0.0);
        let o = b.lit_f32(1.0);
        let v = b.compose(&mut body, b.t_vec4, vec![z, z, z, o]);
        b.store(&mut body, tex3_ptr, v);
    }

    // ---- Standard PICA fragment lighting (matches sources::lighting_source) ----
    if lit {
        let (lcfg, count, bump, shadow) = (lighting[0], lighting[1] as usize, lighting[2], lighting[3]);
        let (fresnel_pri, fresnel_sec, clamp_hi, needs) = (lighting[4] != 0, lighting[5] != 0, lighting[6] != 0, lighting[7]);
        let lookup_cfg = |i: usize| (lighting[8 + i * 3] != 0, lighting[9 + i * 3], lighting[10 + i * 3] != 0);

        let in_q = b.arg_quat.unwrap();
        let len_q = b.math1(&mut body, MathFunction::Length, in_q);
        let f0 = b.lit_f32(0.0);
        let f1 = b.lit_f32(1.0);
        let len_gt = b.bin(&mut body, BinaryOperator::Greater, len_q, f0);
        let len_q4 = b.splat(&mut body, VectorSize::Quad, len_q);
        let q_div = b.bin(&mut body, BinaryOperator::Divide, in_q, len_q4);
        let q_id = b.compose(&mut body, b.t_vec4, vec![f0, f0, f0, f1]);
        let q = b.select(&mut body, len_gt, q_div, q_id);

        let shadow_v = if (shadow & 1) != 0 {
            let s = b.load(&mut body, tex_locals[((shadow >> 4) & 3) as usize].unwrap());
            if (shadow & 0x100) != 0 {
                let one4 = b.splat(&mut body, VectorSize::Quad, f1);
                b.bin(&mut body, BinaryOperator::Subtract, one4, s)
            } else {
                s
            }
        } else {
            b.splat(&mut body, VectorSize::Quad, f1)
        };

        let mut surface_normal = b.compose(&mut body, b.t_vec3, vec![f0, f0, f1]);
        let mut surface_tangent = b.compose(&mut body, b.t_vec3, vec![f1, f0, f0]);
        match bump & 3 {
            1 => {
                let bt = b.load(&mut body, tex_locals[((bump >> 4) & 3) as usize].unwrap());
                let bxyz = b.rgb(&mut body, bt);
                let f2 = b.lit_f32(2.0);
                let one3 = b.vec3_f(&mut body, 1.0);
                let sn0 = b.bin(&mut body, BinaryOperator::Multiply, bxyz, f2);
                surface_normal = b.bin(&mut body, BinaryOperator::Subtract, sn0, one3);
                if (bump & 0x100) != 0 {
                    let sxy = b.xy(&mut body, surface_normal);
                    let dxy = b.math2(&mut body, MathFunction::Dot, sxy, sxy);
                    let rem = b.bin(&mut body, BinaryOperator::Subtract, f1, dxy);
                    let mr = b.math2(&mut body, MathFunction::Max, rem, f0);
                    let sz = b.math1(&mut body, MathFunction::Sqrt, mr);
                    let sx = b.comp(&mut body, surface_normal, 0);
                    let sy = b.comp(&mut body, surface_normal, 1);
                    surface_normal = b.compose(&mut body, b.t_vec3, vec![sx, sy, sz]);
                }
            }
            2 => {
                let bt = b.load(&mut body, tex_locals[((bump >> 4) & 3) as usize].unwrap());
                let bxyz = b.rgb(&mut body, bt);
                let f2 = b.lit_f32(2.0);
                let one3 = b.vec3_f(&mut body, 1.0);
                let st0 = b.bin(&mut body, BinaryOperator::Multiply, bxyz, f2);
                surface_tangent = b.bin(&mut body, BinaryOperator::Subtract, st0, one3);
            }
            _ => {}
        }

        let normal = b.rotate(&mut body, q, surface_normal);
        let tangent = if lcfg == 8 { b.rotate(&mut body, q, surface_tangent) } else { surface_tangent };
        let view = b.rgb(&mut body, b.arg_view.unwrap());
        let norm_view = if (needs & 2) != 0 {
            b.math1(&mut body, MathFunction::Normalize, view)
        } else {
            b.zero(b.t_vec3)
        };

        let diff_sum_rgb = b.local(b.t_vec3);
        let z3 = b.zero(b.t_vec3);
        b.store(&mut body, diff_sum_rgb, z3);
        let diff_sum_a = b.local(b.t_f32);
        b.store(&mut body, diff_sum_a, f1);
        let spec_sum_rgb = b.local(b.t_vec3);
        b.store(&mut body, spec_sum_rgb, z3);
        let spec_sum_a = b.local(b.t_f32);
        b.store(&mut body, spec_sum_a, f1);

        let lights_ptr = b.draw_member_ptr(&mut body, 8);
        let lookups_ptr = b.draw_member_ptr(&mut body, 6);
        const TABLES: [u32; 6] = [DISTRIBUTION0, DISTRIBUTION1, FRESNEL, REFLECT_RED, REFLECT_GREEN, REFLECT_BLUE];

        for slot in 0..count {
            let (flags, number) = (lighting[29 + slot * 2], lighting[30 + slot * 2]);
            let two_sided = (flags & 2) != 0;
            let l_ptr = b.access_idx(&mut body, lights_ptr, slot as u32);

            let light_vec = if (flags & 1) != 0 {
                let dp = b.access_idx(&mut body, l_ptr, 5);
                let dv = b.load(&mut body, dp);
                b.rgb(&mut body, dv)
            } else {
                let pp = b.access_idx(&mut body, l_ptr, 4);
                let pv = b.load(&mut body, pp);
                let pxyz = b.rgb(&mut body, pv);
                let sum = b.bin(&mut body, BinaryOperator::Add, pxyz, view);
                b.math1(&mut body, MathFunction::Normalize, sum)
            };

            let (half_vec, half_unit) = if (needs & 1) != 0 {
                let hv = b.bin(&mut body, BinaryOperator::Add, norm_view, light_vec);
                let hu = b.math1(&mut body, MathFunction::Normalize, hv);
                (hv, hu)
            } else {
                (b.zero(b.t_vec3), b.zero(b.t_vec3))
            };

            let dist_att = if (flags & 16) != 0 {
                let pp = b.access_idx(&mut body, l_ptr, 4);
                let pv = b.load(&mut body, pp);
                let pxyz = b.rgb(&mut body, pv);
                let neg_v = b.unary(&mut body, UnaryOperator::Negate, view);
                let offset = b.bin(&mut body, BinaryOperator::Subtract, neg_v, pxyz);
                let len_o = b.math1(&mut body, MathFunction::Length, offset);
                let dp = b.access_idx(&mut body, l_ptr, 7);
                let dv = b.load(&mut body, dp);
                let dx = b.comp(&mut body, dv, 0);
                let dy = b.comp(&mut body, dv, 1);
                let p0 = b.bin(&mut body, BinaryOperator::Multiply, dy, len_o);
                let p1 = b.bin(&mut body, BinaryOperator::Add, p0, dx);
                let place = b.clamp01_scalar(&mut body, p1);
                let f256 = b.lit_f32(256.0);
                let f255 = b.lit_f32(255.0);
                let p256 = b.bin(&mut body, BinaryOperator::Multiply, place, f256);
                let fl = b.math1(&mut body, MathFunction::Floor, p256);
                let entry = b.math3(&mut body, MathFunction::Clamp, fl, f0, f255);
                let entry_u = b.as_u32(&mut body, entry);
                let delta = b.bin(&mut body, BinaryOperator::Subtract, p256, entry);
                b.table_lookup(&mut body, DISTANCE + number, entry_u, delta)
            } else {
                f1
            };

            let mut v = [f1; 7];
            for i in 0..7 {
                let (enabled, input, absolute) = lookup_cfg(i);
                if !enabled || (i == 6 && (flags & 32) == 0) {
                    v[i] = f1;
                    continue;
                }
                let raw = match input {
                    0 => b.math2(&mut body, MathFunction::Dot, normal, half_unit),
                    1 => b.math2(&mut body, MathFunction::Dot, norm_view, half_unit),
                    2 => b.math2(&mut body, MathFunction::Dot, normal, norm_view),
                    3 => b.math2(&mut body, MathFunction::Dot, light_vec, normal),
                    4 => {
                        let sp = b.access_idx(&mut body, l_ptr, 6);
                        let sv = b.load(&mut body, sp);
                        let sxyz = b.rgb(&mut body, sv);
                        b.math2(&mut body, MathFunction::Dot, light_vec, sxyz)
                    }
                    5 if lcfg == 8 => {
                        let dnh = b.math2(&mut body, MathFunction::Dot, normal, half_unit);
                        let proj = b.bin(&mut body, BinaryOperator::Multiply, normal, dnh);
                        let diff = b.bin(&mut body, BinaryOperator::Subtract, half_unit, proj);
                        b.math2(&mut body, MathFunction::Dot, diff, tangent)
                    }
                    _ => f0,
                };
                let table = if i == 6 { SPOTLIGHT + number } else { TABLES[i] };
                let lp_i = b.access_idx(&mut body, lookups_ptr, i as u32);
                let lpw_ptr = b.access_idx(&mut body, lp_i, 3);
                let lpw = b.load(&mut body, lpw_ptr);
                let scale_f = b.bitcast_f32(&mut body, lpw);
                let lkp = if absolute {
                    let res = if two_sided {
                        b.math1(&mut body, MathFunction::Abs, raw)
                    } else {
                        b.math2(&mut body, MathFunction::Max, raw, f0)
                    };
                    let f256 = b.lit_f32(256.0);
                    let f255 = b.lit_f32(255.0);
                    let r256 = b.bin(&mut body, BinaryOperator::Multiply, res, f256);
                    let fl = b.math1(&mut body, MathFunction::Floor, r256);
                    let e = b.math3(&mut body, MathFunction::Clamp, fl, f0, f255);
                    let eu = b.as_u32(&mut body, e);
                    let delta = b.bin(&mut body, BinaryOperator::Subtract, r256, e);
                    b.table_lookup(&mut body, table, eu, delta)
                } else {
                    let f128 = b.lit_f32(128.0);
                    let fm128 = b.lit_f32(-128.0);
                    let f127 = b.lit_f32(127.0);
                    let r128 = b.bin(&mut body, BinaryOperator::Multiply, raw, f128);
                    let fl = b.math1(&mut body, MathFunction::Floor, r128);
                    let e = b.math3(&mut body, MathFunction::Clamp, fl, fm128, f127);
                    let ei = b.as_i32(&mut body, e);
                    let eu0 = b.as_u32(&mut body, ei);
                    let uff = b.lit_u32(0xFF);
                    let eu = b.bin(&mut body, BinaryOperator::And, eu0, uff);
                    let delta = b.bin(&mut body, BinaryOperator::Subtract, r128, e);
                    b.table_lookup(&mut body, table, eu, delta)
                };
                v[i] = b.bin(&mut body, BinaryOperator::Multiply, scale_f, lkp);
            }

            let green = if lookup_cfg(4).0 { v[4] } else { v[3] };
            let blue = if lookup_cfg(5).0 { v[5] } else { v[3] };
            let reflect_color = b.compose(&mut body, b.t_vec3, vec![v[3], green, blue]);

            let s0p = b.access_idx(&mut body, l_ptr, 0);
            let s0v = b.load(&mut body, s0p);
            let s0rgb = b.rgb(&mut body, s0v);
            let mut spec0 = b.bin(&mut body, BinaryOperator::Multiply, s0rgb, v[0]);

            let s1p = b.access_idx(&mut body, l_ptr, 1);
            let s1v = b.load(&mut body, s1p);
            let s1rgb = b.rgb(&mut body, s1v);
            let rc_s1 = b.bin(&mut body, BinaryOperator::Multiply, reflect_color, s1rgb);
            let mut spec1 = b.bin(&mut body, BinaryOperator::Multiply, rc_s1, v[1]);

            if slot == count - 1 && lookup_cfg(2).0 {
                if fresnel_pri {
                    b.store(&mut body, diff_sum_a, v[2]);
                }
                if fresnel_sec {
                    b.store(&mut body, spec_sum_a, v[2]);
                }
            }

            let dln = b.math2(&mut body, MathFunction::Dot, light_vec, normal);
            let facing = if two_sided {
                b.math1(&mut body, MathFunction::Abs, dln)
            } else {
                b.math2(&mut body, MathFunction::Max, dln, f0)
            };
            let highlights = if clamp_hi {
                let eq0 = b.bin(&mut body, BinaryOperator::Equal, facing, f0);
                b.select(&mut body, eq0, f0, f1)
            } else {
                f1
            };

            if (flags & 12) != 0 {
                let len2 = b.math2(&mut body, MathFunction::Dot, half_vec, half_vec);
                let eq0 = b.bin(&mut body, BinaryOperator::Equal, len2, f0);
                let div = b.bin(&mut body, BinaryOperator::Divide, facing, len2);
                let mn = b.math2(&mut body, MathFunction::Min, div, f1);
                let factor = b.select(&mut body, eq0, f0, mn);
                if (flags & 4) != 0 {
                    spec0 = b.bin(&mut body, BinaryOperator::Multiply, spec0, factor);
                }
                if (flags & 8) != 0 {
                    spec1 = b.bin(&mut body, BinaryOperator::Multiply, spec1, factor);
                }
            }

            let shadowed = (flags & 64) != 0 && (shadow & 1) != 0;
            let dv6 = b.bin(&mut body, BinaryOperator::Multiply, dist_att, v[6]);

            let dp = b.access_idx(&mut body, l_ptr, 2);
            let dv = b.load(&mut body, dp);
            let drgb = b.rgb(&mut body, dv);
            let ap = b.access_idx(&mut body, l_ptr, 3);
            let av = b.load(&mut body, ap);
            let argb = b.rgb(&mut body, av);
            let df = b.bin(&mut body, BinaryOperator::Multiply, drgb, facing);
            let dsum0 = b.bin(&mut body, BinaryOperator::Add, df, argb);
            let mut diffuse = b.bin(&mut body, BinaryOperator::Multiply, dsum0, dv6);
            if shadowed && (shadow & 0x200) != 0 {
                let srgb = b.rgb(&mut body, shadow_v);
                diffuse = b.bin(&mut body, BinaryOperator::Multiply, diffuse, srgb);
            }
            let prev_d = b.load(&mut body, diff_sum_rgb);
            let next_d = b.bin(&mut body, BinaryOperator::Add, prev_d, diffuse);
            b.store(&mut body, diff_sum_rgb, next_d);

            let ssum0 = b.bin(&mut body, BinaryOperator::Add, spec0, spec1);
            let hdv6 = b.bin(&mut body, BinaryOperator::Multiply, highlights, dv6);
            let mut specular = b.bin(&mut body, BinaryOperator::Multiply, ssum0, hdv6);
            if shadowed && (shadow & 0x400) != 0 {
                let srgb = b.rgb(&mut body, shadow_v);
                specular = b.bin(&mut body, BinaryOperator::Multiply, specular, srgb);
            }
            let prev_s = b.load(&mut body, spec_sum_rgb);
            let next_s = b.bin(&mut body, BinaryOperator::Add, prev_s, specular);
            b.store(&mut body, spec_sum_rgb, next_s);
        }

        if (shadow & 0x800) != 0 {
            let sa = b.comp(&mut body, shadow_v, 3);
            if fresnel_pri {
                let cur = b.load(&mut body, diff_sum_a);
                let nxt = b.bin(&mut body, BinaryOperator::Multiply, cur, sa);
                b.store(&mut body, diff_sum_a, nxt);
            }
            if fresnel_sec {
                let cur = b.load(&mut body, spec_sum_a);
                let nxt = b.bin(&mut body, BinaryOperator::Multiply, cur, sa);
                b.store(&mut body, spec_sum_a, nxt);
            }
        }

        let ga = b.draw_member_load(&mut body, 7);
        let ga_rgb = b.rgb(&mut body, ga);
        let d_rgb0 = b.load(&mut body, diff_sum_rgb);
        let d_rgb = b.bin(&mut body, BinaryOperator::Add, d_rgb0, ga_rgb);
        let d_a = b.load(&mut body, diff_sum_a);
        let dr = b.comp(&mut body, d_rgb, 0);
        let dg = b.comp(&mut body, d_rgb, 1);
        let db = b.comp(&mut body, d_rgb, 2);
        let d4 = b.compose(&mut body, b.t_vec4, vec![dr, dg, db, d_a]);
        let fp_q = b.quantize_vec4(&mut body, d4);
        b.store(&mut body, fp_ptr.unwrap(), fp_q);

        let s_rgb = b.load(&mut body, spec_sum_rgb);
        let s_a = b.load(&mut body, spec_sum_a);
        let sr = b.comp(&mut body, s_rgb, 0);
        let sg = b.comp(&mut body, s_rgb, 1);
        let sb = b.comp(&mut body, s_rgb, 2);
        let s4 = b.compose(&mut body, b.t_vec4, vec![sr, sg, sb, s_a]);
        let fs_q = b.quantize_vec4(&mut body, s4);
        b.store(&mut body, fs_ptr.unwrap(), fs_q);
    }

    // ---- Primary & 6 TEV combiner stages ----
    let primary = b.clamp01_vec(&mut body, b.arg_color.unwrap(), VectorSize::Quad);
    let prev_ptr = b.local(b.t_vec4);
    if plan.ending == 0 {
        let z = b.zero(b.t_vec4);
        b.store(&mut body, prev_ptr, z);
    } else {
        b.store(&mut body, prev_ptr, primary);
    }

    let colors_ptr = b.draw_member_ptr(&mut body, 10);
    let (held_ptr, next_buf_ptr) = if plan.need_held {
        let hp = b.local(b.t_vec4);
        let z = b.zero(b.t_vec4);
        b.store(&mut body, hp, z);
        let np = b.local(b.t_vec4);
        let c6_ptr = b.access_idx(&mut body, colors_ptr, 6);
        let c6 = b.load(&mut body, c6_ptr);
        b.store(&mut body, np, c6);
        (Some(hp), Some(np))
    } else {
        (None, None)
    };

    let inputs_n = |op: u32| match op {
        0 => 1,
        4 | 8 | 9 => 3,
        _ => 2,
    };
    let passes = |stage: usize| {
        constants[stage] & 0x000F_000F == 0x000F_000F
            && constants[6 + stage] & 0x700F == 0
            && constants[12 + stage] & 0x000F_000F == 0
            && constants[18 + stage] == 0
    };
    let ops = |stage: usize| ((constants[12 + stage] & 0xF).min(9), ((constants[12 + stage] >> 16) & 0xF).min(9));

    for (stage, &(written, held_m, copied)) in plan.wanted.iter().enumerate() {
        let (source, operand, scale) = (constants[stage], constants[6 + stage], constants[18 + stage]);
        if !passes(stage) && written != 0 {
            let (color_op, alpha_op) = ops(stage);

            let load_src = |b: &mut Builder, blk: &mut Block, src: u32| -> Handle<Expression> {
                match src {
                    0 => primary,
                    1 => b.load(blk, fp_ptr.unwrap()),
                    2 => b.load(blk, fs_ptr.unwrap()),
                    3..=6 => b.load(blk, tex_locals[(src - 3) as usize].unwrap()),
                    0xD => b.load(blk, held_ptr.unwrap()),
                    0xE => {
                        let cp = b.access_idx(blk, colors_ptr, stage as u32);
                        b.load(blk, cp)
                    }
                    _ => b.load(blk, prev_ptr),
                }
            };

            let eval_color_op = |b: &mut Builder, blk: &mut Block, v: Handle<Expression>, opnd: u32| -> Handle<Expression> {
                let one_f = b.lit_f32(1.0);
                match opnd {
                    0x1 => {
                        let o3 = b.vec3_f(blk, 1.0);
                        let vr = b.rgb(blk, v);
                        b.bin(blk, BinaryOperator::Subtract, o3, vr)
                    }
                    0x2 => { let a = b.comp(blk, v, 3); b.splat(blk, VectorSize::Tri, a) }
                    0x3 => { let a = b.comp(blk, v, 3); let d = b.bin(blk, BinaryOperator::Subtract, one_f, a); b.splat(blk, VectorSize::Tri, d) }
                    0x4 => { let r = b.comp(blk, v, 0); b.splat(blk, VectorSize::Tri, r) }
                    0x5 => { let r = b.comp(blk, v, 0); let d = b.bin(blk, BinaryOperator::Subtract, one_f, r); b.splat(blk, VectorSize::Tri, d) }
                    0x8 => { let g = b.comp(blk, v, 1); b.splat(blk, VectorSize::Tri, g) }
                    0x9 => { let g = b.comp(blk, v, 1); let d = b.bin(blk, BinaryOperator::Subtract, one_f, g); b.splat(blk, VectorSize::Tri, d) }
                    0xC => { let bl = b.comp(blk, v, 2); b.splat(blk, VectorSize::Tri, bl) }
                    0xD => { let bl = b.comp(blk, v, 2); let d = b.bin(blk, BinaryOperator::Subtract, one_f, bl); b.splat(blk, VectorSize::Tri, d) }
                    _ => b.rgb(blk, v),
                }
            };

            let eval_alpha_op = |b: &mut Builder, blk: &mut Block, v: Handle<Expression>, opnd: u32| -> Handle<Expression> {
                let one_f = b.lit_f32(1.0);
                match opnd {
                    0 => b.comp(blk, v, 3),
                    1 => { let a = b.comp(blk, v, 3); b.bin(blk, BinaryOperator::Subtract, one_f, a) }
                    2 => b.comp(blk, v, 0),
                    3 => { let r = b.comp(blk, v, 0); b.bin(blk, BinaryOperator::Subtract, one_f, r) }
                    4 => b.comp(blk, v, 1),
                    5 => { let g = b.comp(blk, v, 1); b.bin(blk, BinaryOperator::Subtract, one_f, g) }
                    6 => b.comp(blk, v, 2),
                    _ => { let bl = b.comp(blk, v, 2); b.bin(blk, BinaryOperator::Subtract, one_f, bl) }
                }
            };

            let eval_combine = |b: &mut Builder, blk: &mut Block, op: u32, is_vec3: bool, args: &[Handle<Expression>]| -> Handle<Expression> {
                let (one, zero, half) = if is_vec3 {
                    (b.vec3_f(blk, 1.0), b.vec3_f(blk, 0.0), b.vec3_f(blk, 0.5))
                } else {
                    (b.lit_f32(1.0), b.lit_f32(0.0), b.lit_f32(0.5))
                };
                match op {
                    0 => args[0],
                    1 => b.bin(blk, BinaryOperator::Multiply, args[0], args[1]),
                    2 => {
                        let s = b.bin(blk, BinaryOperator::Add, args[0], args[1]);
                        b.math2(blk, MathFunction::Min, s, one)
                    }
                    3 => {
                        let s = b.bin(blk, BinaryOperator::Add, args[0], args[1]);
                        let d = b.bin(blk, BinaryOperator::Subtract, s, half);
                        b.math3(blk, MathFunction::Clamp, d, zero, one)
                    }
                    4 => {
                        let t0 = b.bin(blk, BinaryOperator::Multiply, args[0], args[2]);
                        let om = b.bin(blk, BinaryOperator::Subtract, one, args[2]);
                        let t1 = b.bin(blk, BinaryOperator::Multiply, args[1], om);
                        b.bin(blk, BinaryOperator::Add, t0, t1)
                    }
                    5 => {
                        let d = b.bin(blk, BinaryOperator::Subtract, args[0], args[1]);
                        b.math2(blk, MathFunction::Max, d, zero)
                    }
                    6 | 7 if !is_vec3 => args[0],
                    6 | 7 => {
                        let f2 = b.lit_f32(2.0);
                        let f1 = b.vec3_f(blk, 1.0);
                        let a0s = b.bin(blk, BinaryOperator::Multiply, args[0], f2);
                        let a0 = b.bin(blk, BinaryOperator::Subtract, a0s, f1);
                        let a1s = b.bin(blk, BinaryOperator::Multiply, args[1], f2);
                        let a1 = b.bin(blk, BinaryOperator::Subtract, a1s, f1);
                        let dp = b.math2(blk, MathFunction::Dot, a0, a1);
                        let cl = b.clamp01_scalar(blk, dp);
                        b.splat(blk, VectorSize::Tri, cl)
                    }
                    8 => {
                        let m = b.bin(blk, BinaryOperator::Multiply, args[0], args[1]);
                        let s = b.bin(blk, BinaryOperator::Add, m, args[2]);
                        b.math2(blk, MathFunction::Min, s, one)
                    }
                    _ => {
                        let s = b.bin(blk, BinaryOperator::Add, args[0], args[1]);
                        let m = b.math2(blk, MathFunction::Min, s, one);
                        b.bin(blk, BinaryOperator::Multiply, m, args[2])
                    }
                }
            };

            let rgb_val = if (written & 1) != 0 || color_op == 7 {
                let mut cargs = Vec::with_capacity(3);
                for i in 0..inputs_n(color_op) {
                    let s = load_src(&mut b, &mut body, (source >> (i * 4)) & 0xF);
                    cargs.push(eval_color_op(&mut b, &mut body, s, (operand >> (i * 4)) & 0xF));
                }
                Some(eval_combine(&mut b, &mut body, color_op, true, &cargs))
            } else {
                None
            };

            let alpha_val = if (written & 2) != 0 && color_op == 7 {
                Some(b.comp(&mut body, rgb_val.unwrap(), 0))
            } else if (written & 2) != 0 {
                let mut aargs = Vec::with_capacity(3);
                for i in 0..inputs_n(alpha_op) {
                    let s = load_src(&mut b, &mut body, (source >> (16 + i * 4)) & 0xF);
                    aargs.push(eval_alpha_op(&mut b, &mut body, s, (operand >> (12 + i * 4)) & 0x7));
                }
                Some(eval_combine(&mut b, &mut body, alpha_op, false, &aargs))
            } else {
                None
            };

            let apply_scale = |b: &mut Builder, blk: &mut Block, v: Handle<Expression>, raw: u32| -> Handle<Expression> {
                match raw & 3 {
                    1 => { let f2 = b.lit_f32(2.0); b.bin(blk, BinaryOperator::Multiply, v, f2) }
                    2 => { let f4 = b.lit_f32(4.0); b.bin(blk, BinaryOperator::Multiply, v, f4) }
                    _ => v,
                }
            };

            match written {
                1 => {
                    let r = apply_scale(&mut b, &mut body, rgb_val.unwrap(), scale);
                    let rc = b.clamp01_vec(&mut body, r, VectorSize::Tri);
                    let prev = b.load(&mut body, prev_ptr);
                    let rr = b.comp(&mut body, rc, 0);
                    let rg = b.comp(&mut body, rc, 1);
                    let rb = b.comp(&mut body, rc, 2);
                    let pa = b.comp(&mut body, prev, 3);
                    let next = b.compose(&mut body, b.t_vec4, vec![rr, rg, rb, pa]);
                    b.store(&mut body, prev_ptr, next);
                }
                2 => {
                    let a = apply_scale(&mut b, &mut body, alpha_val.unwrap(), scale >> 16);
                    let ac = b.clamp01_scalar(&mut body, a);
                    let pa_ptr = b.access_idx(&mut body, prev_ptr, 3);
                    b.store(&mut body, pa_ptr, ac);
                }
                _ => {
                    let r = apply_scale(&mut b, &mut body, rgb_val.unwrap(), scale);
                    let a = apply_scale(&mut b, &mut body, alpha_val.unwrap(), scale >> 16);
                    let rr = b.comp(&mut body, r, 0);
                    let rg = b.comp(&mut body, r, 1);
                    let rb = b.comp(&mut body, r, 2);
                    let v4 = b.compose(&mut body, b.t_vec4, vec![rr, rg, rb, a]);
                    let vc = b.clamp01_vec(&mut body, v4, VectorSize::Quad);
                    b.store(&mut body, prev_ptr, vc);
                }
            }
        }
        if held_m != 0 {
            let nb = b.load(&mut body, next_buf_ptr.unwrap());
            b.store(&mut body, held_ptr.unwrap(), nb);
        }
        if (copied & 1) != 0 && (copied & 2) != 0 {
            let pv = b.load(&mut body, prev_ptr);
            b.store(&mut body, next_buf_ptr.unwrap(), pv);
        } else if (copied & 1) != 0 {
            let pv = b.load(&mut body, prev_ptr);
            let nb = b.load(&mut body, next_buf_ptr.unwrap());
            let pr = b.comp(&mut body, pv, 0);
            let pg = b.comp(&mut body, pv, 1);
            let pb = b.comp(&mut body, pv, 2);
            let na = b.comp(&mut body, nb, 3);
            let v4 = b.compose(&mut body, b.t_vec4, vec![pr, pg, pb, na]);
            b.store(&mut body, next_buf_ptr.unwrap(), v4);
        } else if (copied & 2) != 0 {
            let pv = b.load(&mut body, prev_ptr);
            let pa = b.comp(&mut body, pv, 3);
            let na_ptr = b.access_idx(&mut body, next_buf_ptr.unwrap(), 3);
            b.store(&mut body, na_ptr, pa);
        }
    }

    // ---- Final byte truncation, alpha test, fog, NO_COLOR/NO_ALPHA ----
    let prev = b.load(&mut body, prev_ptr);
    let f255 = b.lit_f32(255.0);
    let scaled = b.bin(&mut body, BinaryOperator::Multiply, prev, f255);
    let color_init = b.math1(&mut body, MathFunction::Floor, scaled);
    let color_ptr = b.local(b.t_vec4);
    b.store(&mut body, color_ptr, color_init);

    if alpha_test {
        let func_id = (constants[27] >> 4) & 7;
        match func_id {
            0 => body.push(Statement::Kill, Span::UNDEFINED),
            1 => {}
            _ => {
                let op = match func_id {
                    2 => BinaryOperator::Equal,
                    3 => BinaryOperator::NotEqual,
                    4 => BinaryOperator::Less,
                    5 => BinaryOperator::LessEqual,
                    6 => BinaryOperator::Greater,
                    _ => BinaryOperator::GreaterEqual,
                };
                let ca = b.comp(&mut body, color_init, 3);
                let ref_v = b.draw_member_load(&mut body, 11);
                let ref_x = b.comp(&mut body, ref_v, 0);
                let ok = b.bin(&mut body, op, ca, ref_x);
                let fail = b.unary(&mut body, UnaryOperator::LogicalNot, ok);
                let mut kill_blk = Block::new();
                kill_blk.push(Statement::Kill, Span::UNDEFINED);
                body.push(Statement::If { condition: fail, accept: kill_blk, reject: Block::new() }, Span::UNDEFINED);
            }
        }
    }

    if fog {
        let depth = b.comp(&mut body, b.arg_frag_coord.unwrap(), 2);
        let d_adj = if (constants[24] & 0x1_0000) != 0 {
            let f1 = b.lit_f32(1.0);
            b.bin(&mut body, BinaryOperator::Subtract, f1, depth)
        } else {
            depth
        };
        let f128 = b.lit_f32(128.0);
        let idx = b.bin(&mut body, BinaryOperator::Multiply, d_adj, f128);
        let fl_idx = b.math1(&mut body, MathFunction::Floor, idx);
        let f0 = b.lit_f32(0.0);
        let f127 = b.lit_f32(127.0);
        let entry = b.math3(&mut body, MathFunction::Clamp, fl_idx, f0, f127);
        let entry_u = b.as_u32(&mut body, entry);
        let fog_base = b.lit_u32(FOG_TABLE);
        let tbl_idx = b.bin(&mut body, BinaryOperator::Add, fog_base, entry_u);
        let tables_g = b.global_expr(b.g_tables.unwrap());
        let tables_arr = b.access_idx(&mut body, tables_g, 0);
        let lkp_ptr = b.access(&mut body, tables_arr, tbl_idx);
        let lkp = b.load(&mut body, lkp_ptr);
        let lx = b.comp(&mut body, lkp, 0);
        let ly = b.comp(&mut body, lkp, 1);
        let frac = b.bin(&mut body, BinaryOperator::Subtract, idx, entry);
        let lyf = b.bin(&mut body, BinaryOperator::Multiply, ly, frac);
        let fac0 = b.bin(&mut body, BinaryOperator::Add, lx, lyf);
        let factor = b.clamp01_scalar(&mut body, fac0);

        let fog_u = b.draw_member_load(&mut body, 12);
        let fx = b.comp(&mut body, fog_u, 0);
        let uff = b.lit_u32(0xFF);
        let u8_ = b.lit_u32(8);
        let u16_ = b.lit_u32(16);
        let fr0 = b.bin(&mut body, BinaryOperator::And, fx, uff);
        let fg0 = b.bin(&mut body, BinaryOperator::ShiftRight, fx, u8_);
        let fg1 = b.bin(&mut body, BinaryOperator::And, fg0, uff);
        let fb0 = b.bin(&mut body, BinaryOperator::ShiftRight, fx, u16_);
        let fb1 = b.bin(&mut body, BinaryOperator::And, fb0, uff);
        let fr = b.as_f32(&mut body, fr0);
        let fg = b.as_f32(&mut body, fg1);
        let fb = b.as_f32(&mut body, fb1);
        let fog_col = b.compose(&mut body, b.t_vec3, vec![fr, fg, fb]);

        let c_now = b.load(&mut body, color_ptr);
        let c_rgb = b.rgb(&mut body, c_now);
        let c_a = b.comp(&mut body, c_now, 3);
        let f1 = b.lit_f32(1.0);
        let omf = b.bin(&mut body, BinaryOperator::Subtract, f1, factor);
        let t0 = b.bin(&mut body, BinaryOperator::Multiply, factor, c_rgb);
        let t1 = b.bin(&mut body, BinaryOperator::Multiply, omf, fog_col);
        let mix_rgb = b.bin(&mut body, BinaryOperator::Add, t0, t1);
        let fl_rgb = b.math1(&mut body, MathFunction::Floor, mix_rgb);
        let nr = b.comp(&mut body, fl_rgb, 0);
        let ng = b.comp(&mut body, fl_rgb, 1);
        let nb = b.comp(&mut body, fl_rgb, 2);
        let c_new = b.compose(&mut body, b.t_vec4, vec![nr, ng, nb, c_a]);
        b.store(&mut body, color_ptr, c_new);
    }

    let c_final = b.load(&mut body, color_ptr);
    let f255_4 = b.splat(&mut body, VectorSize::Quad, f255);
    let written = b.bin(&mut body, BinaryOperator::Divide, c_final, f255_4);
    let out_val = match (no_color, no_alpha) {
        (false, false) => written,
        (true, true) => b.zero(b.t_vec4),
        (true, false) => {
            let z = b.lit_f32(0.0);
            let a = b.comp(&mut body, written, 3);
            b.compose(&mut body, b.t_vec4, vec![z, z, z, a])
        }
        (false, true) => {
            let r = b.comp(&mut body, written, 0);
            let g = b.comp(&mut body, written, 1);
            let bl = b.comp(&mut body, written, 2);
            let z = b.lit_f32(0.0);
            b.compose(&mut body, b.t_vec4, vec![r, g, bl, z])
        }
    };
    body.push(Statement::Return { value: Some(out_val) }, Span::UNDEFINED);

    let module = b.finish(body);

    let half_full_locs = if !lit && crate::fast_with(crate::speedup::HALF) {
        let mut locs = Vec::new();
        if vuse.tc01 { locs.push(1); }
        if vuse.tc2 { locs.push(2); }
        if vuse.view { locs.push(5); }
        Some(locs)
    } else {
        None
    };

    Some(DirectFrag { module, half_full_locs })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::raster::vulkan;

    #[test]
    fn direct_fragment_ir_validates_unlit_and_lit() {
        // 1. Unlit + 2 textures + BORDER + APART + alpha test + fog + held buffer
        let mut c = [0u32; FRAGMENT_CONSTANTS];
        c[0] = 0x0003_0003;
        c[1] = 0x0004_0004;
        c[2] = 0x000D_000D;
        c[12] = 0x0001_0001;
        c[14] = 0x0002_0002;
        c[24] = 5 | 0x1100; // fog + buffer copy on stage 0
        c[25] = 0x3 | (1 << 24); // unit0+1, unit0 APART, BORDER
        c[27] = 1 | (6 << 4); // alpha test >
        let push_modes: &[bool] = if cfg!(debug_assertions) { &[false] } else { &[false, true] };
        for &push_constants in push_modes {
            let df = build_fragment_module(&c, false, &[], push_constants).expect("unlit must build");
            let words = vulkan::spirv_from_module(ShaderStage::Fragment, &df.module, df.half_full_locs.as_deref())
                .expect("unlit must validate and emit SPIR-V");
            assert!(words.len() > 20 && words[0] == 0x0723_0203);
        }

        // 2. Full PICA fragment lighting (bump + shadow + directional/point + dist + spot + fresnel + geometric factor)
        let mut shape = vec![0u32; 29];
        shape[0] = 8; // config 8 (rotated tangent + anisotropic)
        shape[1] = 4; // 4 lights
        shape[2] = 1 | (1 << 4) | 0x100; // bump normal from unit1 with reconstructed Z
        shape[3] = 1 | 0x100 | 0x200 | 0x400 | 0x800; // shadow unit0 inverted, pri+sec+alpha
        shape[4] = 1; // fresnel primary
        shape[5] = 1; // fresnel secondary
        shape[6] = 1; // clamp highlights
        shape[7] = 3; // needs half + view
        // Enable all 7 lookups with mix of absolute & signed
        for i in 0..7 {
            shape[8 + i * 3] = 1;
            shape[9 + i * 3] = (i as u32) % 6;
            shape[10 + i * 3] = (i % 2) as u32;
        }
        shape.extend([
            1 | 2 | 4 | 32 | 64, 0,       // dir + two-sided + geo0 + spot + shadow
            8 | 16 | 32 | 64, 1,          // point + geo1 + dist + spot + shadow
            1 | 16, 2,                    // dir + dist
            0, 3,                         // simple point
        ]);

        let mut c_lit = [0u32; FRAGMENT_CONSTANTS];
        c_lit[0] = 0x0001_0001; // frag_pri
        c_lit[1] = 0x002F_002F; // prev + frag_sec
        c_lit[2..6].fill(0x000F_000F); // pass-through
        c_lit[13] = 0x0002_0002; // stage1 add
        c_lit[25] = 0x3 | SHADOW | (1 << 21); // unit0 shadow + unit1 bump
        c_lit[26] = 1;
        c_lit[27] = 0x200; // NO_ALPHA
        for &push_constants in push_modes {
            let df_lit = build_fragment_module(&c_lit, false, &shape, push_constants).expect("lit must build");
            let w_lit = vulkan::spirv_from_module(ShaderStage::Fragment, &df_lit.module, None)
                .expect("lit must validate and emit SPIR-V");
            assert!(w_lit.len() > 2500 && w_lit[0] == 0x0723_0203);
        }
    }
}
