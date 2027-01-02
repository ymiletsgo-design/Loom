use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::rc::Rc;

use crate::{BinaryOp, ColorRef, Instr, Node, NodeKind, Prop, PropKey, PropValue, Value};

use super::exprs::location_of;
use super::lint::near_argument;
use super::{
    Codegen, CompileError, ComponentSlots, MAX_LOCALS, PRELUDE_BASE, Result, Scope, SlotBinding, error, refuse,
};
use super::lint::nearest_name;
use crate::features::Kind;
use crate::syntax::{
    Arg, ArgValue, Component, Expr as Ast, Location, LoomType, Modifier, PureBinding, Stmt, TimerBinding, TypeShape,
    View,
};

const SPAN_MODIFIERS: [&str; 20] = [
    "bold", "italic", "monospaced", "rounded", "code", "fontWeight", "weight", "fontSize", "size", "font", "color",
    "foreground", "kerning", "background", "strikethrough", "underline", "spoiler", "emoji", "image", "link",
];

const IDENTITY_FIELDS: [&str; 2] = ["id", "key"];
const SCALAR_ELEMENT_TYPES: [&str; 6] = ["string", "int", "double", "number", "bool", "date"];

const OPAQUE_SCREENS: [&str; 2] = ["Screen", "FillScreen"];
const MAX_SPANS: usize = 256;
const MAX_LOCALS_BEFORE_LIST: i32 = 64;
pub(super) const VIEWS: [&str; 46] = [
    "VStack", "HStack", "ZStack", "Text", "Image", "Spacer", "Divider", "Button", "Toggle", "CheckBox", "RadioButton",
    "TextField", "Slider", "ProgressBar", "ScrollView", "Pager", "List", "LazyVStack", "LazyHStack", "LazyVGrid",
    "HList", "Grid", "Rectangle", "Rect", "Circle", "Group", "Wrap", "Spinner", "StepSlider", "Media", "Scene3D",
    "Particles", "Segments", "ComboBox", "ViewThatFits", "Svg", "RadialProgress", "PieChart", "SearchField",
    "TokenField", "FireTimer", "TimePicker", "Waveform", "ColorPicker", "CodeField", "Chart",
];
const SCENE_VIEWS: [&str; 10] =
    ["Sprites3D", "Emitter3D", "Mesh", "Light", "Voxels", "Terrain", "Model", "GlyphGrass", "NavGrid", "Particles3D"];

#[derive(Clone, PartialEq)]
pub(super) enum LoopIdentity {
    Field(String),
    IdOrKey,
    Position,
    Records,
    Dynamic,
    Reorderable,
    Value,
}

pub(super) fn dedupe(props: Vec<Prop>) -> Vec<Prop> {
    let mut seen = HashSet::new();
    let mut out: Vec<Prop> = props
        .into_iter()
        .rev()
        .filter(|p| {
            matches!(p.key, PropKey::ChangeOf | PropKey::OnChangeOf | PropKey::AppModifier) || seen.insert(p.key)
        })
        .collect();
    out.reverse();
    out
}

pub(super) fn literal_member(e: &Ast, scope: &Scope, depth: usize) -> Option<(Ast, Scope)> {
    if depth >= 16 {
        return None;
    }
    let base = match e {
        Ast::Field(base, ..) | Ast::Index(base, _) => base,
        _ => return None,
    };
    let (mut value, mut origin) = (base.as_ref().clone(), scope.clone());
    while let Ast::Ident(name, _) = &value {
        let (resolved, caller) = origin.lookup_param(name)?;
        value = Rc::unwrap_or_clone(resolved);
        origin = caller;
    }
    if let Some(pair) = literal_member(&value, &origin, depth + 1) {
        (value, origin) = pair;
    }
    let item = match (e, value) {
        (Ast::Field(_, name, _), Ast::Record(fields)) => fields.into_iter().rev().find(|(k, _)| k == name)?.1,
        (Ast::Index(_, idx), Ast::List(items)) => {
            let Ast::Literal(Value::Int(i)) = idx.as_ref() else { return None };
            items.into_iter().nth(usize::try_from(*i).ok()?)?
        }
        _ => return None,
    };
    Some((item, origin))
}

pub(super) fn is_binding(e: &Ast, scope: &Scope) -> bool {
    match e {
        Ast::Binding(..) => true,
        Ast::Field(..) | Ast::Index(..) => literal_member(e, scope, 0).is_some_and(|(v, s)| is_binding(&v, &s)),
        Ast::Ident(name, _) => scope.lookup_param(name).is_some_and(|(ast, s)| is_binding(&ast, &s)),
        _ => false,
    }
}

pub(super) fn binding_advice(kind: Option<NodeKind>, label: &str) -> String {
    let rule = format!(
        "{label}: takes $slot, a whole state slot, or a component parameter that was given one; a field or a list item cannot be bound"
    );
    let tail = match kind {
        Some(NodeKind::Toggle) => "; pass the value and change it in an action: Toggle(value: item.on).onTap { … }",
        Some(NodeKind::CheckBox) => "; pass the value and change it in an action: CheckBox(value: item.on).onTap { … }",
        Some(NodeKind::RadioButton) => {
            "; pass the value and change it in an action: RadioButton(value: item.on).onTap { … }"
        }
        Some(NodeKind::Slider) => {
            "; pass the value and change it in an action: Slider(item.level).onChange { … newValue … }"
        }
        Some(NodeKind::TextField | NodeKind::SearchField | NodeKind::TokenField | NodeKind::CodeField) => {
            "; keep the text in a slot of its own and copy it into the item in .onChange { … newValue … }"
        }
        Some(NodeKind::Segments) => {
            "; pass the value and change it in an action: Segments(titles: …, selected: item.mode).onChange { … newValue … }"
        }
        _ => "; pass the value as a plain argument and change it in .onChange { … newValue … }",
    };
    rule + tail
}

pub(super) fn declares_slot(name: &str, views: &[View]) -> bool {
    views.iter().any(|v| match v {
        View::Slot(declared, _, fallback, _) => {
            declared == name || declares_slot(name, fallback.as_deref().unwrap_or_default())
        }
        View::Conditional(_, yes, no) => {
            declares_slot(name, yes) || declares_slot(name, no.as_deref().unwrap_or_default())
        }
        View::ForEach { body, .. } => declares_slot(name, body),
        View::Call { children, modifiers, .. } => {
            declares_slot(name, children.as_deref().unwrap_or_default())
                || modifiers.iter().any(|m| declares_slot(name, m.views.as_deref().unwrap_or_default()))
        }
        View::Content => name == "content",
        View::Local(..) => false,
    })
}

fn slots_for(codegen: &mut Codegen<'_>, children: &[View], scope: &Scope, loc: Location) -> Result<ComponentSlots> {
    let mut bindings: HashMap<String, SlotBinding> = HashMap::new();
    let mut content = Vec::new();
    for child in children {
        let View::Slot(name, arguments, Some(body), l) = child else {
            content.push(child.clone());
            continue;
        };
        let mut parameters: Vec<String> = Vec::new();
        for argument in arguments {
            let Ast::Ident(parameter, _) = argument else {
                return Err(error("slot parameters must be names", Some(*l)));
            };
            codegen.spend(parameters.len(), Some(*l))?;
            if parameters.contains(parameter) {
                return Err(error(format!("duplicate slot parameter {parameter}"), Some(*l)));
            }
            parameters.push(parameter.clone());
        }
        if bindings.contains_key(name) {
            return Err(error(format!("duplicate slot {name}"), Some(*l)));
        }
        bindings
            .insert(name.clone(), SlotBinding { parameters, body: body.as_slice().into(), loc: *l, implicit: false });
    }
    if !content.is_empty() {
        if bindings.contains_key("content") {
            return Err(error("use either trailing content or an explicit content slot", Some(loc)));
        }
        bindings
            .insert("content".into(), SlotBinding { parameters: vec![], body: content.into(), loc, implicit: true });
    }
    let unused: BTreeSet<String> = bindings.keys().cloned().collect();
    Ok(ComponentSlots { scope: scope.clone(), bindings, unused: unused.into() })
}

fn axis_of(
    args: &mut Vec<Arg>,
    vertical: NodeKind,
    horizontal: NodeKind,
    what: &str,
    loc: Location,
) -> Result<NodeKind> {
    let mut kind = vertical;
    let mut kept = Vec::new();
    for a in args.drain(..) {
        let labelled = a.label.as_deref() == Some("axis");
        let axis = match (&a.value, a.label.is_none() || labelled) {
            (ArgValue::Expr(Ast::EnumCase(v)), true) => v.to_string(),
            (ArgValue::Expr(Ast::Literal(Value::String(v))), true) if labelled => v.to_string(),
            (ArgValue::Expr(_), true) if labelled => {
                return Err(error(format!("{what} axis must be .horizontal or .vertical"), a.loc.or(Some(loc))));
            }
            _ => {
                kept.push(a);
                continue;
            }
        };
        kind = match axis.as_str() {
            "horizontal" => horizontal,
            "vertical" => vertical,
            _ => return Err(error(format!("{what} axis must be .horizontal or .vertical"), a.loc.or(Some(loc)))),
        };
    }
    *args = kept;
    Ok(kind)
}

fn collect_free_expr(names: &[&str], e: &Ast, bound: &HashSet<String>, found: &mut BTreeSet<String>) {
    match e {
        Ast::Ident(name, _) => {
            if names.contains(&name.as_str()) && !bound.contains(name) {
                found.insert(name.clone());
            }
        }
        Ast::Literal(_) | Ast::Binding(..) | Ast::EnumCase(_) => {}
        Ast::Interpolation(items) | Ast::List(items) => {
            items.iter().for_each(|i| collect_free_expr(names, i, bound, found))
        }
        Ast::Record(fields) => fields.iter().for_each(|f| collect_free_expr(names, &f.1, bound, found)),
        Ast::Unary(_, a) | Ast::Field(a, _, _) => collect_free_expr(names, a, bound, found),
        Ast::Binary(_, a, b) | Ast::Index(a, b) => {
            collect_free_expr(names, a, bound, found);
            collect_free_expr(names, b, bound, found);
        }
        Ast::Ternary(a, b, c) => {
            collect_free_expr(names, a, bound, found);
            collect_free_expr(names, b, bound, found);
            collect_free_expr(names, c, bound, found);
        }
        Ast::Call(call, args, _) => {
            if let Some(owner) = crate::ops::method_owner(call)
                && names.contains(&owner)
                && !bound.contains(owner)
            {
                found.insert(owner.to_owned());
            }
            args.iter().for_each(|a| collect_free_expr(names, a, bound, found));
        }
        Ast::Lambda(params, body, _) => {
            let mut inner = bound.clone();
            inner.extend(params.iter().cloned());
            collect_free_expr(names, body, &inner, found);
        }
        Ast::Await { args, timeout, .. } => {
            args.iter().for_each(|a| collect_free_expr(names, a, bound, found));
            if let Some(t) = timeout {
                collect_free_expr(names, t, bound, found);
            }
        }
    }
}

fn collect_free(names: &[&str], stmts: &[Stmt], bound: &HashSet<String>, found: &mut BTreeSet<String>) {
    let mut bound = bound.clone();
    for s in stmts {
        match s {
            Stmt::Assign(_, e, _) | Stmt::Compound(_, _, e, _) | Stmt::Append(_, e, _) | Stmt::Remove(_, e, _) => {
                collect_free_expr(names, e, &bound, found);
            }
            Stmt::SetField(_, index, _, b, _) => {
                if let Some(a) = index { collect_free_expr(names, a, &bound, found); }
                collect_free_expr(names, b, &bound, found);
            }
            Stmt::SetIndex(_, a, b, _) => {
                collect_free_expr(names, a, &bound, found);
                collect_free_expr(names, b, &bound, found);
            }
            Stmt::Emit(_, args, _) | Stmt::Host(_, args, _) | Stmt::CallAction { args, .. } => {
                args.iter().for_each(|a| collect_free_expr(names, a, &bound, found));
            }
            Stmt::Await { args, timeout, .. } => {
                args.iter().for_each(|a| collect_free_expr(names, a, &bound, found));
                if let Some(t) = timeout {
                    collect_free_expr(names, t, &bound, found);
                }
            }
            Stmt::Animate(_, body) => collect_free(names, body, &bound, found),
            Stmt::Timer { key, delay, binding, body, .. } => {
                if let Some(k) = key {
                    collect_free_expr(names, k, &bound, found);
                }
                collect_free_expr(names, delay, &bound, found);
                if let TimerBinding::Local { name, .. } = binding {
                    bound.insert(name.clone());
                }
                collect_free(names, body, &bound, found);
            }
            Stmt::IfElse(c, a, b) => {
                collect_free_expr(names, c, &bound, found);
                collect_free(names, a, &bound, found);
                collect_free(names, b, &bound, found);
            }
            Stmt::Local { name, value, .. } => {
                collect_free_expr(names, value, &bound, found);
                bound.insert(name.clone());
            }
            Stmt::ForEach { item, index, items, body, .. } => {
                collect_free_expr(names, items, &bound, found);
                let mut inner = bound.clone();
                inner.insert(item.clone());
                if let Some(i) = index {
                    inner.insert(i.clone());
                }
                collect_free(names, body, &inner, found);
            }
            Stmt::TryCatch { body, error, catch_body, .. } => {
                collect_free(names, body, &bound, found);
                let mut inner = bound.clone();
                if let Some(e) = error {
                    inner.insert(e.clone());
                }
                collect_free(names, catch_body, &inner, found);
            }
            Stmt::Return(e, _) => {
                if let Some(e) = e {
                    collect_free_expr(names, e, &bound, found);
                }
            }
            Stmt::Toggle(..) | Stmt::CancelTimer(..) => {}
        }
    }
}

impl Codegen<'_> {
    fn add_at(&mut self, loc: Option<Location>, node: Node, scope: &Scope) -> i32 {
        let index = self.add(node);
        if let (Some(loc), Some(sites)) = (loc, &mut self.view_sites) {
            sites.symbols.node_sites.insert(index, sites.site(loc, scope.module()));
        }
        index
    }

    pub(super) fn views(&mut self, list: &[View], scope: &Scope) -> Result<Vec<i32>> {
        self.spend(list.len(), None)?;
        let mut out = Vec::new();
        let mut i = 0;
        while i < list.len() {
            if !matches!(list[i], View::Local(..)) {
                out.extend(self.view(&list[i], scope)?);
                i += 1;
                continue;
            }
            let inner = scope.child();
            let mut props: Vec<Prop> = Vec::new();
            let mut first = None;
            while i < list.len() && props.len() < 64 {
                let View::Local(name, e, l, declared) = &list[i] else { break };
                if self.branches.tracking() {
                    inner.0.let_values.borrow_mut().insert(loom_strings::canonical(name).into_owned(), e.clone());
                }
                if let Some(declared) = declared {
                    self.validate_type(declared, Some(*l), &BTreeSet::new())?;
                    self.require_type(e, declared, &inner, Some(*l), 0)?;
                }
                if let Some((expression, closure_scope)) = self.closure(e, &inner) {
                    if !props.is_empty() {
                        break;
                    }
                    if scope.depth() >= 128 {
                        return Err(error("too many closure bindings", Some(*l)));
                    }
                    let binding = inner.child();
                    binding.set_param(name, expression, closure_scope);
                    binding.mark_let(name);
                    out.extend(self.views(&list[i + 1..], &binding)?);
                    return Ok(out);
                }
                let inferred = match declared {
                    Some(t) => Some(t.clone()),
                    None if self.checks_types() => Some(self.type_of(e, &inner, 0)),
                    None => None,
                };
                if let Some(c) = self.constant(e, &inner)? {
                    inner.bind_constant(name, c, &self.constant_scope);
                } else {
                    if inner.local_count() >= MAX_LOCALS {
                        return Err(error(format!("more than {MAX_LOCALS} locals in scope"), Some(*l)));
                    }
                    let reference = self.expr_ref(e, &inner)?;
                    props.push(Prop::new(PropKey::Items, PropValue::Expr(reference)));
                    first.get_or_insert(*l);
                    inner.bind_local(name, false);
                }
                inner.mark_let(name);
                inner.set_type(name, inferred);
                i += 1;
            }
            let rest = self.views(&list[i..], &inner)?;
            if props.is_empty() {
                out.extend(rest);
            } else if !rest.is_empty() {
                let mut node = Node::new(NodeKind::Bind, props, rest);
                node.locals = scope.local_count().clamp(0, 255) as u8;
                out.push(self.add_at(first, node, scope));
            }
            return Ok(out);
        }
        Ok(out)
    }

    pub(super) fn modifier_target_locals(&self, index: i32, caller_locals: i32) -> i32 {
        let mut node = &self.nodes[index as usize];
        if node.kind != NodeKind::Bind {
            return caller_locals;
        }
        while node.children.len() == 1 && self.nodes[node.children[0] as usize].kind == NodeKind::Bind {
            node = &self.nodes[node.children[0] as usize];
        }
        i32::from(node.locals) + node.props.len() as i32
    }

    fn field_event(m: &Modifier) -> bool {
        m.name == "onFocus" || (m.name == "onChange" && !m.args.iter().any(|a| a.label.as_deref() == Some("of")))
    }

    fn field_name(m: &Modifier) -> bool {
        matches!(m.name.as_str(), "accessibility" | "accessibilityLabel" | "label")
            && m.args.iter().all(|a| matches!(a.label.as_deref(), None | Some("label")))
    }

    fn only_field(&self, target: i32, locals: i32, modifiers: &[Modifier]) -> Option<(i32, i32)> {
        if !modifiers.iter().any(Self::field_event) {
            return None;
        }
        let mut pending = vec![(target, locals, false)];
        let mut found = None;
        while let Some((index, mut active, repeated)) = pending.pop() {
            let node = &self.nodes[index as usize];
            if node.kind == NodeKind::TextField || node.kind.is_field_input() {
                if index == target || repeated || found.is_some() {
                    return None;
                }
                found = Some((index, active));
                continue;
            }
            if node.kind == NodeKind::Bind {
                active = active.max(i32::from(node.locals) + node.props.len() as i32);
            }
            let repeated = repeated || node.kind == NodeKind::ForEach;
            pending.extend(node.children.iter().map(|&child| (child, active, repeated)));
        }
        found
    }

    fn replace_modified(&mut self, index: i32, mut node: Node, loc: Location) -> Result<()> {
        check_tap_point(node.kind, &node.props, loc)?;
        check_secret_field(node.kind, &node.props, loc)?;
        check_secret_text(node.kind, &node.props, loc)?;
        check_scroll_insets(node.kind, &node.props, loc)?;
        node.props = dedupe(node.props);
        let old = std::mem::replace(&mut self.nodes[index as usize], node);
        if self.notes.is_none() { self.repeated.replace(index, old); }
        Ok(())
    }

    pub(super) fn modifier_target(&mut self, index: i32) -> i32 {
        let node = &self.nodes[index as usize];
        if node.kind != NodeKind::Bind {
            return index;
        }
        if node.children.len() == 1 {
            return self.modifier_target(node.children[0]);
        }
        let children = node.children.clone();
        let stack = self.add(Node::new(NodeKind::Vstack, vec![], children));
        self.nodes[index as usize].children = vec![stack];
        stack
    }

    fn view(&mut self, v: &View, scope: &Scope) -> Result<Vec<i32>> {
        match v {
            View::Local(..) => Ok(vec![]),
            View::Content => self.expand_slot("content", &[], Some(&[]), scope, None),
            View::Slot(name, arguments, fallback, loc) => {
                self.expand_slot(name, arguments, fallback.as_deref(), scope, Some(*loc))
            }
            View::Conditional(cond, then, otherwise) => {
                let fallback = otherwise.as_deref().unwrap_or_default();
                let chain = std::iter::successors(Some(fallback), |next| match next {
                    [View::Conditional(_, _, rest)] => Some(rest.as_deref().unwrap_or_default()),
                    _ => None,
                });
                let later = chain.filter_map(|next| match next {
                    [View::Conditional(cond, ..)] => Some(cond),
                    _ => None,
                });
                self.lint_repeated_condition(cond, later, scope);
                if self.unrolling > 0
                    && let Some(c) = self.constant(cond, scope)?
                {
                    return self.views(if c.is_truthy() { then } else { fallback }, scope);
                }
                let mut prepared = None;
                if !cond.contains_lambda() {
                    let before = self.exprs.len();
                    let mut code = Vec::new();
                    match self.constant_into(cond, scope, &mut code) {
                        Ok(Some(c)) if location_of(cond).is_some() => {
                            let (selected, hidden) =
                                if c.is_truthy() { (then.as_slice(), fallback) } else { (fallback, then.as_slice()) };
                            return self.folded_views(
                                location_of(cond).unwrap_or_default(),
                                !c.is_truthy(),
                                selected,
                                hidden,
                                scope,
                            );
                        }
                        Ok(None)
                            if !self.fold_exceeded && before == self.exprs.len() && code.len() <= super::CODE_LIMIT =>
                        {
                            prepared = Some(code)
                        }
                        _ => {}
                    }
                }
                let then_children = self.views(then, scope)?;
                let mut children = vec![self.add(Node::new(NodeKind::Group, vec![], then_children))];
                if let Some(o) = otherwise {
                    let else_children = self.views(o, scope)?;
                    children.push(self.add(Node::new(NodeKind::Group, vec![], else_children)));
                }
                let condition = if let Some(code) = prepared {
                    PropValue::Expr(self.intern(code))
                } else if let Some(value) = self.folded_property(cond, scope)? {
                    value
                } else {
                    self.prop_value(cond, scope)?
                };
                if let PropValue::Constant(c) = &condition {
                    let pick = if c.is_truthy() { children.first() } else { children.get(1) };
                    return Ok(pick.map(|&p| self.nodes[p as usize].children.clone()).unwrap_or_default());
                }
                let props = vec![Prop::new(PropKey::Condition, condition)];
                Ok(vec![self.add_at(location_of(cond), Node::new(NodeKind::Conditional, props, children), scope)])
            }
            View::ForEach { inline: true, item, index, items, body, loc, .. } => {
                let Some((elements, origin)) = self.unrolled_items(items, scope) else {
                    return Err(error(
                        "inline for repeats a list literal when compiling: write the list in place or pass it through component parameters and record fields, with at most 256 items; use for to repeat a list that is known only at run time",
                        Some(*loc),
                    ));
                };
                let ty = if self.checks_types() { self.type_of(items, scope, 0).iterated().cloned() } else { None };
                let mut out = Vec::new();
                let shadowed = [Some(item), index.as_ref()];
                let stored = self.stored_list(items, &shadowed, body, elements.len(), scope)?;
                let storing = stored.as_ref().map(|(name, _)| scope.storing(name));
                let outer = scope;
                let scope = storing.as_ref().unwrap_or(scope);
                for (position, element) in elements.into_iter().enumerate() {
                    self.expansion("inline", "for", Some(*loc))?;
                    let inner = scope.child();
                    inner.set_param(item, element, origin.clone());
                    if ty.is_some() {
                        inner.set_type(item, ty.clone());
                    }
                    if let Some(name) = index {
                        inner.bind_constant(name, Value::Int(position as i64), &self.constant_scope);
                    }
                    self.unrolling += 1;
                    let children = self.views(body, &inner);
                    self.unrolling -= 1;
                    out.extend(children?);
                }
                if let Some((_, value)) = stored
                    && !out.is_empty()
                {
                    let mut node = Node::new(NodeKind::Bind, vec![Prop::new(PropKey::Items, value)], out);
                    node.locals = outer.local_count() as u8;
                    let bind = self.add(node);
                    self.list_binds.insert(bind);
                    return Ok(vec![bind]);
                }
                Ok(out)
            }
            View::ForEach { inline: false, item, index, items, key, body, modifiers, loc } => {
                self.for_each(item, index.as_deref(), items, key.as_ref(), body, modifiers, *loc, scope)
            }
            View::Call { name, args, children, trailing_action, modifiers, loc } => {
                self.call_view(name, args, children.as_deref(), trailing_action.as_deref(), modifiers, *loc, scope)
            }
        }
    }

    pub(super) fn is_one_view(&self, views: &[i32]) -> bool {
        matches!(views, [view] if !self.list_binds.contains(view) || self.nodes[*view as usize].children.len() == 1)
    }

    fn stored_list(
        &mut self,
        items: &Ast,
        shadowed: &[Option<&String>],
        body: &[View],
        count: usize,
        scope: &Scope,
    ) -> Result<Option<(String, PropValue)>> {
        let Ast::Ident(name, _) = items else { return Ok(None) };
        if self.trust != crate::Trust::App
            || count < 2
            || scope.local_count() >= MAX_LOCALS_BEFORE_LIST
            || shadowed.contains(&Some(name))
            || !self.passes_whole(name, body, scope)
        {
            return Ok(None);
        }
        self.unrolling += 1;
        let value = self.prop_value(items, scope);
        self.unrolling -= 1;
        let PropValue::Expr(list) = value? else { return Ok(None) };
        let already_stored = matches!(self.exprs[list as usize].code[..], [crate::Instr::Local(_)]);
        Ok((!already_stored).then(|| (name.clone(), PropValue::Expr(list))))
    }

    fn passes_whole(&self, name: &str, body: &[View], scope: &Scope) -> bool {
        for view in body {
            let View::Local(local, value, _, _) = view else { break };
            if let Ast::Call(function, args, _) = value
                && args.iter().any(|arg| matches!(arg, Ast::Ident(n, _) if n == name))
            {
                let symbol = self.symbol(function, scope.module());
                if self.user_functions.contains_key(&symbol) && !self.inline_bodies.contains_key(&symbol) {
                    return true;
                }
            }
            if local == name {
                break;
            }
        }
        false
    }

    fn for_each(
        &mut self,
        item: &str,
        index: Option<&str>,
        items: &Ast,
        key: Option<&Ast>,
        body: &[View],
        modifiers: &[Modifier],
        loc: Location,
        scope: &Scope,
    ) -> Result<Vec<i32>> {
        let inner = scope.child();
        let base = scope.local_count();
        inner.set_local(item, base);
        inner.mark_loop(item);
        if self.checks_types() || self.infers_types() {
            inner.set_type(item, self.type_of(items, scope, 0).iterated().cloned());
        }
        if (self.infers_types() || self.completing)
            && let Some(index) = index
        {
            inner.set_type(index, Some(LoomType::Named("int".into())));
        }
        let index_name = index.unwrap_or("@index");
        inner.set_local(index_name, base + 1);
        inner.mark_loop(index_name);
        inner.set_local_count(base + 2);
        let reorderable = modifiers.iter().any(|m| m.name == "onMove");
        let first_expr = self.exprs.len();
        let lifted = -2 - self.lifted_loops;
        if reorderable {
            self.lifted_loops += 1;
            inner.set_lifted(base + 1, lifted);
            inner.set_type("lifted", Some(LoomType::Named("bool".into())));
        }
        let mut props = vec![Prop::new(PropKey::Items, self.prop_value(items, scope)?)];
        let identity = if key.is_none() { Some(self.loop_identity(items, scope, reorderable)) } else { None };
        let row_key = match key {
            Some(k) => Some(k.clone()),
            None => identity.as_ref().map(|i| default_loop_key(i, item, index.unwrap_or("@index"), loc)),
        };
        if let Some(k) = row_key {
            props.push(Prop::new(PropKey::Key, self.prop_value(&k, &inner)?));
        }
        for m in modifiers {
            if m.name == "rowHeight" {
                let [Arg { label: None, value: ArgValue::Expr(value), .. }] = m.args.as_slice() else {
                    return Err(error("use one .rowHeight(height) per loop", Some(m.loc)));
                };
                if props.iter().any(|p| p.key == PropKey::RowHeight) {
                    return Err(error("use one .rowHeight(height) per loop", Some(m.loc)));
                }
                let row = scope.child();
                row.set_local(item, base);
                row.set_local_count(base + 1);
                row.set_type(item, inner.lookup_type(item));
                props.push(Prop::new(PropKey::RowHeight, self.prop_value(value, &row)?));
                continue;
            }
            let last = m.args.last();
            let (true, Some(Arg { value: ArgValue::Action(stmts), .. })) = (m.name == "onMove", last) else {
                return Err(error("a for loop takes .rowHeight(height) and .onMove { … }", Some(m.loc)));
            };
            let mut exclusive = false;
            for a in &m.args[..m.args.len() - 1] {
                if a.label.as_deref() == Some("exclusive")
                    && let ArgValue::Expr(e) = &a.value
                    && let Some(Value::Bool(b)) = self.constant(e, scope)?
                {
                    exclusive = b;
                    continue;
                }
                let (Some("hold"), ArgValue::Expr(e)) = (a.label.as_deref(), &a.value) else {
                    return Err(error(".onMove takes only hold: and exclusive:", Some(m.loc)));
                };
                props.push(Prop::new(PropKey::Hold, self.prop_value(e, scope)?));
            }
            let action_scope = self.action_scope(PropKey::OnMove, scope);
            let action = self.action(stmts, &action_scope, exclusive)?;
            props.push(Prop::new(PropKey::OnMove, PropValue::Action(action)));
        }
        let children = self.views(body, &inner)?;
        let mut node = Node::new(NodeKind::ForEach, props, children.clone());
        node.locals = base.clamp(0, 255) as u8;
        let is_dynamic = matches!(node.props[0].value, PropValue::Expr(_));
        let index_node = self.add_at(Some(loc), node, scope);
        if reorderable {
            for e in &mut self.exprs[first_expr..] {
                for i in &mut e.code {
                    if *i == Instr::Lifted(base + 1, lifted) {
                        *i = Instr::Lifted(base + 1, index_node);
                    }
                }
            }
        }
        if self.lints {
            let imported = self.imported_file(scope);
            if loc.offset < PRELUDE_BASE || imported.is_some() {
                let bound = if is_dynamic { self.static_repeat_bound(items, scope) } else { Some(false) };
                if bound != Some(false) {
                    if bound.is_some() {
                        self.func_bounded_repeats.insert(index_node);
                    }
                    let collection = if let Ast::Ident(name, _) = items { name.as_str() } else { "items" };
                    let mut warning = error(
                        format!(
                            "This for loop builds every row at once and its collection has no compile-time bound. Use a List in a ScrollView (or HList, LazyGrid) for long data, or bound it with slice({collection}, 0, 50) using the largest count the design allows, not the length of your mock data"
                        ),
                        Some(loc),
                    );
                    warning.file = imported.clone();
                    self.dynamic_repeat_warnings.insert(index_node, warning.linted("eager-loop"));
                    if let Ast::Ident(name, _) = items {
                        let file = self.file.clone();
                        let constant_list = file.constant_names.contains(name)
                            && scope.lookup_local(name).is_none()
                            && scope.lookup_param(name).is_none()
                            && matches!(file.state.iter().find(|s| s.0 == *name).map(|s| &s.1), Some(Ast::List(_)))
                            && file.sources.iter().all(|s| s.slot != *name);
                        if let (true, Some(&slot)) = (constant_list, self.slots.get(name)) {
                            self.constant_repeat_slots.insert(index_node, slot);
                        }
                    }
                }
                if let Some(identity) = &identity
                    && let Some(mut warning) = self.positional_record_warning(identity, item, base, &children, loc)
                {
                    warning.file = imported;
                    self.append_loop_key_warning(warning);
                }
                if let Some(k) = key
                    && loop_may_repeat(items)
                    && blank_field_key(k, item, index)
                    && self.plain_rows(items, scope)
                {
                    let before = self.warnings.len();
                    let slot = match items {
                        Ast::Ident(name, _) if scope.lookup_local(name).is_none() && scope.lookup_param(name).is_none() => self.slots.get(name).copied(),
                        _ => None,
                    };
                    self.push_input(
                        format!("{item} is a plain value, so a field of it is empty for every row; key by {item} itself or by the row's index"),
                        loc,
                        scope,
                        false,
                        Some("scalar-key"),
                    );
                    if let Some(slot) = slot {
                        self.scalar_key_warnings.extend(self.warnings.drain(before..).map(|warning| (slot, warning)));
                    }
                }
                if let (Some(crate::syntax::Expr::Literal(value)), Ast::Ident(name, _)) = (key, items)
                    && *value != Value::Null
                    && scope.module() == 0
                    && self.slots.contains_key(name)
                    && scope.lookup_local(name).is_none()
                    && scope.lookup_param(name).is_none()
                    && !self.file.constant_names.contains(name)
                    && matches!(self.file.state.iter().find(|s| s.0 == *name).map(|s| &s.1), Some(Ast::List(_)))
                    && self.subtree_nodes(&children).iter().any(|n| matches!(n.kind, NodeKind::Scroll | NodeKind::Hscroll))
                {
                    self.push_input(
                        format!(
                            "the key of this loop is the same for every row, so rows are told apart by their order only: when a row is inserted or removed before another, the scroll position inside a row stays at its place, not with its value; key by a value that differs from row to row, as in key {item}.id"
                        ),
                        loc,
                        scope,
                        false,
                        Some("constant-key"),
                    );
                }
                if matches!(self.type_of(items, scope, 0).unwrapped(), LoomType::Named(name) if name == "string") {
                    self.push_input(
                        "a for loop reads a text as a number, so \"3\" gives 3 rows and a text that is not a number gives none; for the characters of a text, loop over range(count(text)) and use substring(text, i, i + 1)".to_owned(),
                        loc,
                        scope,
                        false,
                        Some("string-loop"),
                    );
                }
            }
        }
        Ok(vec![index_node])
    }

    fn call_view(
        &mut self,
        name: &str,
        args: &[Arg],
        children: Option<&[View]>,
        trailing: Option<&[Stmt]>,
        modifiers: &[Modifier],
        loc: Location,
        scope: &Scope,
    ) -> Result<Vec<i32>> {
        self.spend(1, Some(loc))?;
        let linked = self.symbol(name, scope.module());
        let site = self.view_sites.as_ref().and_then(|sites| {
            if loc.offset < PRELUDE_BASE { Some(loc.offset) } else { sites.caller }
        });
        let declared = self.file.components.get(&linked).or_else(|| self.prelude.component(&linked));
        let component = match declared {
            None if scope.module() != 0 => self.prelude.component(name),
            component => component,
        }.cloned();
        if let Some(component) = component {
            if OPAQUE_SCREENS.contains(&name)
                && component.loc.offset / PRELUDE_BASE == 1
                && self.clear_background()
            {
                return Err(error(
                    format!(
                        "{name} paints .background over the whole view, so a document with meta background = \"clear\" hides what is under it. Use a bare ZStack or VStack with .fillWidth().fillHeight()"
                    ),
                    Some(loc),
                ));
            }
            let module = self.origin(&linked);
            self.repeated.calls += 1;
            let outer = self.view_sites.as_mut().map(|sites| sites.enter(&linked, loc, scope.module(), site));
            let expanded = self.expand(&component, args, children, modifiers, scope, loc, module);
            if let (Some(sites), Some((caller, call))) = (&mut self.view_sites, outer) {
                sites.caller = caller;
                sites.active_call = call;
                if let (Some(start), Ok(nodes)) = (site, &expanded) {
                    for &index in nodes {
                        sites.nodes.entry(index).or_insert(start);
                    }
                }
            }
            return expanded;
        }
        if self.in_3d || SCENE_VIEWS.contains(&name) {
            refuse(Kind::View, name, Some(loc))?;
            if let Some(out) = self.node_3d(name, args, children, trailing, modifiers, scope, loc)? {
                if let (Some(start), Some(sites)) = (site, &mut self.view_sites) {
                    sites.nodes.extend(out.iter().map(|&index| (index, start)));
                }
                return Ok(out);
            }
        }
        match name {
            "Tilemap" | "Sprite" => {}
            _ => refuse(Kind::View, name, Some(loc))?,
        }
        let Some(mut kind) = NodeKind::named(name) else {
            let hint = self.file.misspelled.iter().find(|(at, word, _)| (at.line, at.column) == (loc.line, loc.column) && word == name);
            let unknown = || format!("unknown view {name}{}", self.similar_view(name, scope));
            let message = hint.map_or_else(unknown, |(.., message)| message.clone());
            return Err(error(message, Some(loc)));
        };
        let mut args = Cow::Borrowed(args);
        if kind == NodeKind::List {
            kind = axis_of(args.to_mut(), NodeKind::List, NodeKind::Hlist, "List", loc)?;
        }
        if name == "LazyGrid" || name == "LazyVGrid" {
            if let Some(first) = args.iter().position(|a| a.label.is_none())
                && matches!(args[first].value, ArgValue::Expr(_))
            {
                args.to_mut()[first].label = Some("columns".into());
            }
            let has_columns = args.iter().any(|a| matches!(a.label.as_deref(), Some("columns" | "minCellWidth")));
            if kind != NodeKind::List || !has_columns {
                return Err(error(format!("{name} needs columns: or minCellWidth:"), Some(loc)));
            }
        }
        if kind == NodeKind::Scroll {
            kind = axis_of(args.to_mut(), NodeKind::Scroll, NodeKind::Hscroll, "ScrollView", loc)?;
            if kind == NodeKind::Scroll && args.iter().any(|a| a.label.as_deref() == Some("reveal")) {
                return Err(error("reveal: needs ScrollView(.horizontal)", Some(loc)));
            }
        }
        let mut modifiers = Cow::Borrowed(modifiers);
        for m in modifiers.iter() {
            refuse(Kind::Modifier, &m.name, Some(m.loc))?;
            refuse(Kind::Modifier, &format!("{name}.{}", m.name), Some(m.loc))?;
            self.lint_opacity(m, scope);
        }
        if kind == NodeKind::Scene3D
            && let Some(at) = modifiers.iter().position(|m| m.name == "hoverPaused")
        {
            let m = modifiers.to_mut().remove(at);
            if m.args.len() > 1
                || m.args.first().is_some_and(|a| a.label.is_some())
                || args.iter().any(|a| a.label.as_deref() == Some("hoverPaused"))
            {
                return Err(error("Scene3D takes one .hoverPaused(bool)", Some(m.loc)));
            }
            let value = match m.args.first().map(|a| &a.value) {
                Some(ArgValue::Expr(e)) => e.clone(),
                _ => Ast::Literal(Value::Bool(true)),
            };
            args.to_mut().push(Arg { loc: None, label: Some("hoverPaused".into()), value: ArgValue::Expr(value) });
        }
        if kind == NodeKind::Scene3D
            && let Some(at) = modifiers.iter().position(|m| m.name == "ascii")
        {
            let m = modifiers.to_mut().remove(at);
            if modifiers.iter().any(|other| other.name == "ascii")
                || args.iter().any(|a| a.label.as_deref() == Some("ascii"))
            {
                return Err(error("Scene3D takes one .ascii(…)", Some(m.loc)));
            }
            args.to_mut().push(Arg {
                loc: None,
                label: Some("ascii".into()),
                value: ArgValue::Expr(super::scene3d::scene_ascii(&m)?),
            });
        }
        let mut props: Vec<Prop> = Vec::new();
        let mut child_indices: Vec<i32> = Vec::new();
        let mut plain: Cow<[Arg]> = Cow::Borrowed(&args);
        if matches!(name, "Tilemap" | "Sprite") {
            props.extend(self.game_view(name, &args, scope, loc)?);
            plain = Cow::Borrowed(&[]);
        }
        if name == "MetalView" {
            props.push(self.shader_prop(&args, true, "shader", scope, loc)?);
            plain = Cow::Borrowed(&[]);
        }
        if kind == NodeKind::GlassWave {
            const LABELS: [&str; 11] =
                ["amplitude", "animated", "colors", "crests", "disc", "flat", "level", "max", "rest", "seed", "travel"];
            let mut seen = HashSet::new();
            let mut fields = Vec::new();
            for a in args.iter() {
                let place = a.loc.or(Some(loc));
                let (Some(label), ArgValue::Expr(e)) = (a.label.as_deref(), &a.value) else {
                    return Err(error(format!("GlassWave takes labelled values ({})", LABELS.join(", ")), place));
                };
                if !LABELS.contains(&label) {
                    return Err(error(format!("unknown GlassWave argument {label} ({})", LABELS.join(", ")), place));
                }
                if !seen.insert(label) {
                    return Err(error(format!("GlassWave argument {label} is given twice"), place));
                }
                if label == "level" {
                    props.push(Prop::new(PropKey::Value, self.prop_value(e, scope)?));
                } else {
                    fields.push((label.to_owned(), e.clone()));
                }
            }
            props.push(Prop::new(PropKey::GlassWave, self.prop_value(&Ast::Record(fields), scope)?));
            plain = Cow::Borrowed(&[]);
        }
        if name == "Pager" {
            props.push(Prop::new(PropKey::Pager, PropValue::Constant(Value::Bool(true))));
            plain = Cow::Borrowed(&[]);
            for a in args.iter() {
                let (Some("selection"), ArgValue::Expr(e)) = (a.label.as_deref(), &a.value) else {
                    return Err(error(
                        "Pager takes selection: $page (or a value with .onChange) and its pages as children",
                        a.loc.or(Some(loc)),
                    ));
                };
                if is_binding(e, scope) {
                    let value = self.binding_slot(e, loc, Some(scope), None)?;
                    self.check_bound(kind, &value, e, scope, loc)?;
                    props.push(Prop::new(PropKey::Binding, value));
                } else {
                    props.push(Prop::new(PropKey::Value, self.prop_value(e, scope)?));
                }
            }
        }
        let scene = kind == NodeKind::Scene3D && self.is_scene_3d(&args);
        if name == "Physics" {
            self.physics_props(&args, scope, loc, &mut props)?;
            plain = Cow::Borrowed(&[]);
        } else if scene {
            props.push(self.scene_3d_props(&args, scope, loc)?);
            plain = Cow::Borrowed(&[]);
        } else if matches!(kind, NodeKind::Scene3D | NodeKind::Particles) {
            if self.lints && kind == NodeKind::Scene3D {
                let mut known = super::scene3d::SCENE_LABELS.to_vec();
                known.push("perspective");
                self.check_options(&args, name, &known, name, loc, scope);
            }
            let mut fields = Vec::new();
            plain = Cow::Borrowed(&[]);
            for a in args.iter() {
                match &a.value {
                    ArgValue::Expr(e) if a.label.is_some() || kind == NodeKind::Scene3D => {
                        fields.push((a.label.clone().unwrap_or_else(|| "perspective".into()), e.clone()))
                    }
                    _ => plain.to_mut().push(a.clone()),
                }
            }
            if !fields.is_empty() {
                let key = if kind == NodeKind::Particles { PropKey::Particles } else { PropKey::Transform };
                props.push(Prop::new(key, self.prop_value(&Ast::Record(fields), scope)?));
            }
        }
        if matches!(kind, NodeKind::Chart | NodeKind::ChartPreview | NodeKind::ChartLegend) {
            plain = Cow::Owned(self.chart_arguments(kind, &args, scope, loc, &mut props)?);
        }
        let mut button_exclusive = false;
        if kind == NodeKind::Button
            && let Some(idx) = plain.iter().position(|a| a.label.as_deref() == Some("exclusive"))
        {
            let value = match &plain[idx].value {
                ArgValue::Expr(e) => self.constant(e, scope)?,
                ArgValue::Action(_) => None,
            };
            let Some(Value::Bool(b)) = value else {
                return Err(error("exclusive: must be a constant Bool", plain[idx].loc.or(Some(loc))));
            };
            button_exclusive = b;
            plain.to_mut().remove(idx);
        }
        if self.lints
            && plain.len() > 1
            && !matches!(kind, NodeKind::Button | NodeKind::Toggle)
            && let Some(extra) = plain
                .iter()
                .filter(|arg| {
                    arg.label.is_none() && matches!(&arg.value,ArgValue::Expr(e) if !matches!(e,Ast::Binding(..)))
                })
                .nth(1)
        {
            let hint = if kind == NodeKind::Text {
                r#". Join the parts in one string: Text("\(name): \(value)")"#
            } else {
                ""
            };
            self.report_input(
                format!("{name} takes one argument without a label, so this one replaces the one before it{hint}"),
                extra.loc.unwrap_or(loc),
                scope,
                true,
            );
        }
        let mut sets = Vec::new();
        for a in plain.iter() {
            let (before, loc) = (props.len(), a.loc.unwrap_or(loc));
            self.positional(kind, a, &mut props, &mut child_indices, scope, loc, button_exclusive)?;
            for prop in &props[before..] {
                self.lint_repeated(name, &mut sets, prop.key, a.label.as_deref(), scope, loc);
            }
        }
        if let Some(t) = trailing {
            let action = self.action(t, scope, button_exclusive)?;
            props.push(Prop::new(PropKey::OnTap, PropValue::Action(action)));
        }
        if let Some(c) = children {
            if kind == NodeKind::Text {
                let spans = self.spans(c, scope)?;
                props.push(Prop::new(PropKey::Spans, self.prop_value(&spans, scope)?));
            } else {
                let (was, had_panels) = (self.in_3d, self.panel_3d);
                self.in_3d = scene;
                self.panel_3d = false;
                let result = self.views(c, scope);
                let panels = self.panel_3d;
                self.in_3d = was;
                self.panel_3d = had_panels || panels;
                child_indices.extend(result?);
                if scene && panels {
                    props.push(Prop::new(PropKey::Panel3d, PropValue::Constant(Value::Bool(true))));
                }
            }
        }
        let split = modifiers.iter().position(|m| m.views.is_some()).unwrap_or(modifiers.len());
        self.lint_frame_padding(&modifiers[..split], scope);
        let titled = kind == NodeKind::Button && plain.iter().any(|a| a.label.is_none());
        if titled {
            for m in titled_button_style(&modifiers[..split], loc) {
                self.modifier(&m, &mut props, scope)?;
            }
            self.lint_titled_button_ink(&modifiers[..split], loc, scope);
        }
        for m in &modifiers[..split] {
            self.modifier(m, &mut props, scope)?;
        }
        self.lint_text_transition(&modifiers[..split], kind, name, titled, scope);
        check_tap_point(kind, &props, loc)?;
        check_secret_field(kind, &props, loc)?;
        check_secret_text(kind, &props, loc)?;
        check_scroll_insets(kind, &props, loc)?;
        self.lint_repeated_handler(&props, loc, scope);
        let mut index = self.add(Node::new(kind, dedupe(props), child_indices));
        self.note_timeline(&modifiers[..split], index, scope);
        self.repeated.sites.push(index);
        if let Some(sites) = &mut self.view_sites {
            sites.symbols.node_sites.insert(index, sites.site(loc, scope.module()));
            if let Some(start) = site {
                sites.nodes.insert(index, start);
            }
        }
        if self.lints && self.trust != crate::Trust::App && kind == NodeKind::List {
            let file = self.imported_file(scope);
            if loc.offset < PRELUDE_BASE || file.is_some() {
                let mut warning = error(
                    "This List doesn't scroll by itself, so rows past the visible area are cut off. Put it in a scroll view with a height: ScrollView { List { … } }.grow() (loom docs lists).",
                    Some(loc),
                );
                warning.file = file;
                self.unscrolled_lists.insert(index, warning.linted("unscrolled-list"));
            }
        }
        if split < modifiers.len() {
            index = self.masked(index, &modifiers[split..], scope)?;
        }
        Ok(vec![index])
    }

    fn clear_background(&self) -> bool {
        self.file
            .meta
            .iter()
            .any(|m| m.key == "background" && matches!(&m.value, Ast::Literal(Value::String(v)) if &**v == "clear"))
    }

    fn spans(&mut self, children: &[View], scope: &Scope) -> Result<Ast> {
        let mut items = Vec::new();
        for child in children {
            let View::Call { name, args, children: None, trailing_action: None, modifiers, loc } = child else {
                return Err(error("Text { … } takes only Span(\"…\") children", None));
            };
            if name != "Span" {
                return Err(error("Text { … } takes only Span(\"…\") children", None));
            }
            let text = match (args.len(), args.first().map(|a| &a.value)) {
                (1, Some(ArgValue::Expr(text))) => text.clone(),
                _ => return Err(error("Span takes one text argument", Some(*loc))),
            };
            let mut fields: Vec<(String, Ast)> = vec![("text".into(), text)];
            let truthy = || Ast::Literal(Value::Bool(true));
            for raw in modifiers {
                let m = color_modifier(raw)?.unwrap_or_else(|| raw.clone());
                let name = if m.name == "fill" { "background" } else { m.name.as_str() };
                refuse(Kind::Modifier, &format!("Span.{name}"), Some(m.loc))?;
                let mut values: Vec<(Option<String>, Ast)> = Vec::new();
                for a in &m.args {
                    let ArgValue::Expr(e) = &a.value else {
                        return Err(error("Span modifiers take values", Some(m.loc)));
                    };
                    values.push((a.label.clone(), e.clone()));
                }
                let value = values.first().map(|v| v.1.clone());
                let needs = |what: &str| error(format!(".{} needs {what}", m.name), Some(m.loc));
                let added = fields.len();
                if m.name == "bold" {
                    self.lint_bold(&m, scope);
                }
                let mut push = |k: &str, v: Ast| fields.push((k.to_owned(), v));
                match m.name.as_str() {
                    "bold" => push("weight", super::modifiers::bold_weight(value)),
                    "italic" => push("italic", value.unwrap_or_else(truthy)),
                    "monospaced" | "mono" => push("mono", value.unwrap_or_else(truthy)),
                    "rounded" => push("rounded", value.unwrap_or_else(truthy)),
                    "code" => {
                        push("code", truthy());
                        push("mono", truthy());
                        push("background", Ast::Literal(Value::string(&code_fill())));
                    }
                    "fontWeight" | "weight" => push("weight", value.ok_or_else(|| needs("a weight"))?),
                    "fontSize" | "size" => push("size", value.ok_or_else(|| needs("a size"))?),
                    "font" => {
                        for (label, v) in values {
                            match label.as_deref() {
                                Some("size") => push("size", v),
                                Some("weight") => push("weight", v),
                                _ => return Err(error("Span .font takes size: and weight:", Some(m.loc))),
                            }
                        }
                    }
                    "color" | "foreground" => push("color", value.ok_or_else(|| needs("a colour"))?),
                    "kerning" | "kern" => push("kern", value.ok_or_else(|| needs("a spacing in points"))?),
                    "background" | "fill" | "pill" => {
                        push("background", value.ok_or_else(|| needs("a colour"))?);
                        if m.name == "pill" {
                            push("pill", truthy());
                        }
                        if let Some(pad) = values.iter().find(|v| v.0.as_deref() == Some("padding")) {
                            push("backgroundPadding", pad.1.clone());
                        }
                    }
                    "badge" => {
                        let Some(v) = value else { return Err(error(".badge needs a colour", Some(m.loc))) };
                        push("background", v);
                        push("badge", truthy());
                    }
                    "strikethrough" => push("strike", value.unwrap_or_else(truthy)),
                    "underline" => push("underline", value.unwrap_or_else(truthy)),
                    "spoiler" => push("spoiler", value.unwrap_or_else(truthy)),
                    "emoji" => {
                        push("emoji", value.ok_or_else(|| error(".emoji needs a custom emoji id", Some(m.loc)))?)
                    }
                    "image" => push("image", value.ok_or_else(|| error(".image needs an image name", Some(m.loc)))?),
                    "link" => push("link", value.ok_or_else(|| error(".link needs a target", Some(m.loc)))?),
                    _ => {
                        let near = match m.name.as_str() {
                            "foregroundColor" | "foregroundStyle" => " (did you mean .color?)".to_owned(),
                            other => nearest_name(other, SPAN_MODIFIERS).replace("mean ", "mean ."),
                        };
                        return Err(error(format!("Span has no modifier .{}{near}", m.name), Some(m.loc)));
                    }
                }
                if self.lints {
                    for (_, weight) in fields[added..].iter().filter(|field| field.0 == "weight") {
                        self.lint_value(PropKey::FontWeight, weight, ".weight", scope, m.loc);
                    }
                }
            }
            let mut seen = HashSet::new();
            let mut kept: Vec<(String, Ast)> = fields.into_iter().rev().filter(|f| seen.insert(f.0.clone())).collect();
            kept.reverse();
            items.push(Ast::Record(kept));
        }
        if items.len() > MAX_SPANS {
            return Err(error(format!("a Text with more than {MAX_SPANS} spans"), None));
        }
        Ok(Ast::List(items))
    }

    fn expand(
        &mut self,
        comp: &Rc<Component>,
        args: &[Arg],
        children: Option<&[View]>,
        modifiers: &[Modifier],
        scope: &Scope,
        loc: Location,
        module: i32,
    ) -> Result<Vec<i32>> {
        if self.expansion_depth >= 32 {
            return Err(error(format!("component {} expands too deeply", comp.name), Some(loc)));
        }
        self.expansion("component", &comp.name, Some(loc))?;
        self.spend(comp.params.len() + args.len(), Some(loc))?;
        self.expansion_depth += 1;
        let result = self.expand_inner(comp, args, children, modifiers, scope, loc, module);
        self.expansion_depth -= 1;
        result
    }

    fn expand_inner(
        &mut self,
        comp: &Rc<Component>,
        args: &[Arg],
        children: Option<&[View]>,
        modifiers: &[Modifier],
        scope: &Scope,
        loc: Location,
        module: i32,
    ) -> Result<Vec<i32>> {
        let inner = Scope::component(module, comp.clone(), loc);
        inner.set_local_count(scope.local_count());
        let mut positional_index = 0;
        let mut positional = Vec::new();
        let mut named = vec![None; comp.params.len()];
        for arg in args {
            let Some(label) = &arg.label else {
                positional.push(arg);
                continue;
            };
            let site = arg.loc.or(Some(loc));
            let Some(index) = comp.params.iter().position(|p| p.0 == *label) else {
                let near = nearest_name(label, comp.params.iter().map(|p| p.0.as_str()));
                return Err(error(format!("unknown parameter {label} for {}{near}", comp.name), site));
            };
            self.charge(index);
            if named[index].replace(arg).is_some() {
                return Err(error(format!("duplicate argument {label}"), site));
            }
        }

        for ((pname, default), argument) in comp.params.iter().zip(named) {
            let mut site = Some(loc);
            let value = if let Some(a) = argument {
                site = a.loc.or(site);
                let ArgValue::Expr(e) = &a.value else {
                    return Err(error(format!("parameter {pname} needs a value"), site));
                };
                Some(e)
            } else if let Some(Arg { value: ArgValue::Expr(e), loc: arg_loc, .. }) = positional.get(positional_index) {
                site = arg_loc.or(site);
                positional_index += 1;
                Some(e)
            } else {
                None
            };
            if let Some(v) = value {
                if let Some(ty) = comp.param_types.get(pname) {
                    self.require_type(v, ty, scope, site, 0)?;
                }
                inner.set_param(pname, v.clone(), scope.clone());
            } else if let Some(d) = default {
                let defaults = match d {
                    Ast::Literal(_) | Ast::EnumCase(_) => self.constant_scope.clone(),
                    Ast::List(items) if items.is_empty() => self.constant_scope.clone(),
                    _ => {
                        let defaults = Scope::root(module);
                        defaults.set_local_count(inner.local_count());
                        defaults.set_params(inner.params());
                        defaults.set_local_types(inner.local_types());
                        defaults
                    }
                };
                if let Some(ty) = comp.param_types.get(pname) {
                    self.require_type(d, ty, &defaults, Some(loc), 0).map_err(|mut e| {
                        e.message = format!("the default of {pname} in component {}: {}", comp.name, e.message);
                        e
                    })?;
                }
                if !defaults.0.params.borrow().is_empty() {
                    self.spend(comp.params.len(), Some(loc))?;
                }
                inner.set_param(pname, d.clone(), defaults);
            } else {
                return Err(error(format!("missing argument {pname} for {}", comp.name), Some(loc)));
            }
            let ty = match comp.param_types.get(pname) {
                Some(t) => Some(t.clone()),
                None if self.checks_types() => value.map(|v| self.type_of(v, scope, 0)),
                None => None,
            };
            inner.set_type(pname, ty);
        }
        if module == 0 {
            inner.set_caller(scope.clone());
        }
        if let Some(arg) = positional.get(positional_index) {
            return Err(error(format!("too many arguments for {}", comp.name), arg.loc.or(Some(loc))));
        }
        if let Some(children) = children {
            inner.set_slots(Some(Rc::new(slots_for(self, children, scope, loc)?)));
        }
        let user = self.notes.as_mut().map(|n| {
            let user = n.user;
            if loc.offset < PRELUDE_BASE {
                n.user = Some(loc);
            }
            user
        });
        let mut out = self.component_views(comp, &inner)?;
        if let (Some(notes), Some(user)) = (&mut self.notes, user) {
            notes.user = user;
        }
        if let Some(slots) = inner.0.component_slots.borrow().as_ref() {
            let unused = slots.unused.borrow();
            for name in unused.iter() {
                let binding = &slots.bindings[name];
                if !binding.implicit && (self.unrolling == 0 || !declares_slot(name, &comp.body)) {
                    return Err(error(format!("unknown slot {name} for {}", comp.name), Some(binding.loc)));
                }
            }
            if unused.contains("content") && slots.bindings.get("content").is_some_and(|b|
                b.implicit && b.body.iter().any(|v| !matches!(v, View::Content)))
                && !declares_slot("content", &comp.body)
            {
                self.report_input(format!("{} has no `content`, so the views in this {{ … }} are never shown. Write content in {} where they belong, or fill one of its slots with slot name {{ … }}", comp.name, comp.name), loc, scope, true);
            }
        }
        if !modifiers.is_empty() {
            for m in modifiers {
                refuse(Kind::Modifier, &m.name, Some(m.loc))?;
            }
            if out.len() != 1 {
                out = vec![self.add(Node::new(NodeKind::Vstack, vec![], out))];
            }
            let split = modifiers.iter().position(|m| m.views.is_some()).unwrap_or(modifiers.len());
            let target_locals = self.modifier_target_locals(out[0], scope.local_count());
            let target = self.modifier_target(out[0]);
            let mut node = self.nodes[target as usize].clone();
            self.lint_frame_padding(&modifiers[..split], scope);
            let mut added: Vec<(String, Vec<Prop>)> = Vec::new();
            let scoped = |count| {
                if count <= scope.local_count() { return scope.clone() }
                let child = scope.child();
                child.set_local_count(count);
                child
            };
            let modifier_scope = scoped(target_locals);
            let mut field = self.only_field(target, target_locals, &modifiers[..split])
                .map(|(index, locals)| (index, self.nodes[index as usize].clone(), scoped(locals)));
            for m in &modifiers[..split] {
                if let Some((_, routed, field_scope)) = &mut field
                    && (m.name == "id" || Self::field_name(m) || Self::field_event(m))
                {
                    self.modifier(m, &mut routed.props, field_scope)?;
                    continue;
                }
                let before = node.props.len();
                self.modifier(m, &mut node.props, &modifier_scope)?;
                if node.kind.is_transparent() {
                    added.push((m.name.clone(), node.props[before..].to_vec()));
                }
            }
            if !added.is_empty() {
                self.lint_transparent_modifiers(&added, &node.props, &comp.name, node.kind, scope, loc);
            }
            self.replace_modified(target, node, loc)?;
            self.note_timeline(&modifiers[..split], target, scope);
            if let Some((index, routed, _)) = field {
                self.replace_modified(index, routed, loc)?;
            }
            if split < modifiers.len() {
                out = vec![self.masked(out[0], &modifiers[split..], scope)?];
            }
        }
        Ok(out)
    }

    fn masked(&mut self, index: i32, modifiers: &[Modifier], scope: &Scope) -> Result<i32> {
        let Some(first) = modifiers.first() else { return Ok(index) };
        let Some(views) = &first.views else { return Ok(index) };
        let content = self.views(views, scope)?;
        let mask = self.add(Node::new(
            NodeKind::Zstack,
            vec![Prop::new(PropKey::MaskContent, PropValue::Constant(Value::Bool(true)))],
            content,
        ));
        let rest = &modifiers[1..];
        let split = rest.iter().position(|m| m.views.is_some()).unwrap_or(rest.len());
        let mut props = vec![Prop::new(PropKey::Mask, PropValue::Constant(Value::string("content")))];
        for m in &rest[..split] {
            self.modifier(m, &mut props, scope)?;
        }
        let wrapper = self.add(Node::new(NodeKind::Zstack, dedupe(props), vec![index, mask]));
        if split < rest.len() { self.masked(wrapper, &rest[split..], scope) } else { Ok(wrapper) }
    }

    fn chart_arguments(
        &mut self,
        kind: NodeKind,
        args: &[Arg],
        scope: &Scope,
        loc: Location,
        props: &mut Vec<Prop>,
    ) -> Result<Vec<Arg>> {
        let mut remaining = Vec::new();
        let mut options = None;
        let mut fields = Vec::new();
        for (index, arg) in args.iter().enumerate() {
            let loc = arg.loc.unwrap_or(loc);
            let label = arg.label.as_deref();
            let e = match &arg.value {
                ArgValue::Action(stmts) => {
                    let key = argument_action_key(label)
                        .ok_or_else(|| error(unknown_action_argument(label.unwrap_or("")), Some(loc)))?;
                    self.action_prop(key, stmts, scope, false, props)?;
                    continue;
                }
                ArgValue::Expr(e) => e,
            };
            let key = match label {
                Some("type") => PropKey::ChartType,
                Some("series") => PropKey::Series,
                Some("x") => PropKey::AxisX,
                Some("range") => PropKey::ChartRange,
                Some("visible") => PropKey::ChartVisible,
                None if index == 0 && kind == NodeKind::ChartLegend => PropKey::Series,
                None if index == 0 => PropKey::ChartType,
                Some("options") => {
                    options = Some(e);
                    continue;
                }
                Some(
                    name @ ("dualAxis" | "xFormat" | "currency" | "rate" | "zoomable" | "zoomed" | "zoomToPie"
                    | "header" | "title" | "style" | "animated" | "loading" | "skeletonSeries" | "error"
                    | "strings" | "minRange" | "paged"),
                ) => {
                    fields.push((name.to_owned(), e.clone()));
                    continue;
                }
                _ => {
                    remaining.push(arg.clone());
                    continue;
                }
            };
            let value = if matches!(key, PropKey::ChartVisible | PropKey::ChartRange) && is_binding(e, scope) {
                self.binding_slot(e, loc, Some(scope), None)?
            } else {
                self.prop_value(e, scope)?
            };
            props.push(Prop::new(key, value));
        }
        if !fields.is_empty() {
            if let Some(base) = options {
                fields.insert(0, ("_base".into(), base.clone()));
            }
            props.push(Prop::new(PropKey::ChartOptions, self.prop_value(&Ast::Record(fields), scope)?));
        } else if let Some(base) = options {
            props.push(Prop::new(PropKey::ChartOptions, self.prop_value(base, scope)?));
        }
        Ok(remaining)
    }

    fn positional(
        &mut self,
        kind: NodeKind,
        arg: &Arg,
        props: &mut Vec<Prop>,
        children: &mut Vec<i32>,
        scope: &Scope,
        loc: Location,
        exclusive: bool,
    ) -> Result<()> {
        let e = match &arg.value {
            ArgValue::Action(stmts) => {
                let Some(key) = argument_action_key(arg.label.as_deref()) else {
                    return Err(error(unknown_action_argument(arg.label.as_deref().unwrap_or("")), Some(loc)));
                };
                return self.action_prop(key, stmts, scope, exclusive, props);
            }
            ArgValue::Expr(e) => e,
        };
        use NodeKind as K;
        if let Some(label) = arg.label.as_deref() {
            let mut put = |this: &mut Self, key: PropKey| -> Result<()> {
                let value = this.prop_value(e, scope)?;
                props.push(Prop::new(key, value));
                Ok(())
            };
            match (kind, label) {
                (K::TextField, "text")
                | (K::SearchField, "text")
                | (K::TokenField, "text")
                | (K::Slider, "value")
                | (K::Toggle | K::CheckBox | K::RadioButton, "isOn")
                | (K::CodeField, "code")
                | (_, "binding") => {
                    let value = self.binding_slot(e, loc, Some(scope), Some(binding_advice(Some(kind), label)))?;
                    self.check_bound(kind, &value, e, scope, loc)?;
                    props.push(Prop::new(PropKey::Binding, value));
                }
                (K::Vstack | K::Hstack | K::Zstack, "alignment") => {
                    put(self, PropKey::Align)?;
                    self.lint_value(PropKey::Align, e, "alignment:", scope, loc);
                }
                (K::Hscroll, "reveal") => put(self, PropKey::Text)?,
                (K::Scroll | K::Hscroll, "offset") => {
                    let value =
                        self.slot_target(e, "offset: takes a state binding: ScrollView(offset: $y)", loc, scope)?;
                    props.push(Prop::new(PropKey::ScrollBinding, value));
                }
                (K::Hscroll, "wheel") => {
                    let value = match e {
                        Ast::Literal(Value::String(mode)) if mode.as_ref() == "horizontal" => Value::Bool(true),
                        Ast::Literal(Value::String(mode)) if mode.as_ref() == "pass" => Value::string("pass"),
                        _ => return Err(error("wheel: must be \"horizontal\" or \"pass\"", Some(loc))),
                    };
                    props.push(Prop::new(PropKey::StripWheel, PropValue::Constant(value)));
                }
                (K::Media, "state") => put(self, PropKey::EmbedState)?,
                (K::Image, "marker") if loc.offset / PRELUDE_BASE == 1 => {
                    let Ast::Literal(Value::String(marker)) = e else {
                        return Err(error("marker requires a string literal", Some(loc)));
                    };
                    props.push(Prop::new(PropKey::EmbedState, PropValue::Constant(Value::String(marker.clone()))));
                }
                (K::SearchField | K::TokenField | K::CodeField, "chrome") => {
                    let Ast::Literal(Value::Bool(drawn)) = e else {
                        return Err(error("chrome: takes true or false", Some(loc)));
                    };
                    if !drawn {
                        props.push(Prop::new(PropKey::StripWheel, PropValue::Constant(Value::Bool(true))));
                    }
                }
                (K::CheckBox, "mixed") => put(self, PropKey::Markers)?,
                (K::FireTimer, "deadline") => put(self, PropKey::Value)?,
                (K::FireTimer, "timeout") => put(self, PropKey::MaxValue)?,
                (K::FireTimer, "colors") => put(self, PropKey::Steps)?,
                (K::FireTimer, "disc") => put(self, PropKey::Inset)?,
                (K::ColorPicker, "color") => put(self, PropKey::Markers)?,
                (K::TimePicker, "time") => put(self, PropKey::Markers)?,
                (K::FireTimer, "paused") => put(self, PropKey::Hold)?,
                (K::FireTimer, "sparksWhilePaused") => put(self, PropKey::Markers)?,
                (K::CodeField, "count") => put(self, PropKey::Columns)?,
                (K::PieChart, "items") | (K::TokenField, "tokens") => put(self, PropKey::Steps)?,
                (K::KeyEntry, "text") => put(self, PropKey::Text)?,
                (K::KeyEntry, "selection") | (K::TokenField, "failed") => put(self, PropKey::Markers)?,
                (K::Waveform, "from") => put(self, PropKey::MinValue)?,
                (K::Waveform, "to") => put(self, PropKey::MaxValue)?,
                (K::Waveform, "outside") => put(self, PropKey::OffTint)?,
                (K::Waveform, "played") => put(self, PropKey::Tint)?,
                _ => {
                    let Some(key) = PropKey::named(label) else {
                        let near = near_argument(label, element_labels(kind), true);
                        return Err(error(format!("unknown argument {label}{near}"), Some(loc)));
                    };
                    let value = self.prop_value(e, scope)?;
                    self.lint_theme(key, &value, e, scope, loc);
                    if self.lints {
                        self.lint_value(key, e, format_args!("{label}:"), scope, loc);
                    }
                    props.push(Prop::new(key, value));
                }
            }
            return Ok(());
        }
        if matches!(e, Ast::Binding(..)) {
            let value = self.binding_slot(e, loc, Some(scope), None)?;
            self.check_bound(kind, &value, e, scope, loc)?;
            props.push(Prop::new(PropKey::Binding, value));
            return Ok(());
        }
        let key = match kind {
            K::Text => PropKey::Text,
            K::Svg => {
                let index = self.vector(e, scope, loc)?;
                props.push(Prop::new(PropKey::Svg, PropValue::Constant(Value::Int(index as i64))));
                return Ok(());
            }
            K::Image | K::Media | K::Particles => PropKey::Image,
            K::TextField | K::SearchField | K::TokenField => PropKey::Placeholder,
            K::Progress | K::Slider | K::StepSlider => PropKey::Value,
            K::Grid => PropKey::Columns,
            K::RadialProgress => PropKey::Text,
            K::InfiniteProgress => PropKey::Progress,
            K::VoiceBlob => PropKey::Value,
            K::Waveform => PropKey::Peaks,
            K::PieChart => PropKey::Steps,
            K::Rect => PropKey::PathData,
            K::Vstack | K::Hstack | K::Zstack | K::List | K::Hlist | K::Wrap => PropKey::Spacing,
            K::Button | K::Toggle => {
                let mut label_props = vec![Prop::new(PropKey::Text, self.prop_value(e, scope)?)];
                if kind == K::Button {
                    label_props.push(Prop::new(PropKey::LineLimit, PropValue::Constant(Value::Int(1))));
                }
                children.push(self.add(Node::new(K::Text, label_props, vec![])));
                return Ok(());
            }
            _ => return Err(error(format!("{} takes no positional arguments", kind.name()), Some(loc))),
        };
        let value = self.prop_value(e, scope)?;
        props.push(Prop::new(key, value));
        Ok(())
    }

    pub(super) fn binding_slot(
        &self,
        e: &Ast,
        loc: Location,
        scope: Option<&Scope>,
        advice: Option<String>,
    ) -> Result<PropValue> {
        if let (Ast::Ident(name, _) | Ast::Binding(name, _), Some(scope)) = (e, scope)
            && let Some((ast, s)) = scope.lookup_param(name)
        {
            let next_loc = match e {
                Ast::Binding(_, l) => *l,
                _ => loc,
            };
            return self.binding_slot(&ast, next_loc, Some(&s), advice);
        }
        if let Some(scope) = scope
            && let Some((value, origin)) = literal_member(e, scope, 0)
        {
            return self.binding_slot(&value, loc, Some(&origin), advice);
        }
        let rule = advice.unwrap_or_else(|| binding_advice(None, "binding"));
        let Ast::Binding(name, l) = e else {
            return Err(error(format!("expected a $binding: {rule}"), location_of(e).or(Some(loc))));
        };
        let Some(&slot) = self.slots.get(name).filter(|_| !scope.is_some_and(|s| s.declares_own(name))) else {
            let near = scope.map_or_else(String::new, |scope| self.similar_state(name, scope));
            return Err(error(format!("unknown state {name}{near}: {rule}"), Some(*l)));
        };
        Ok(PropValue::Binding(slot))
    }

    pub(super) fn slot_target(&mut self, e: &Ast, message: &str, loc: Location, scope: &Scope) -> Result<PropValue> {
        if is_binding(e, scope)
            && let PropValue::Binding(slot) = self.binding_slot(e, loc, Some(scope), None)?
        {
            return Ok(PropValue::Constant(Value::Int(i64::from(slot))));
        }
        Err(error(message, Some(loc)))
    }

    fn expand_slot(
        &mut self,
        name: &str,
        arguments: &[Ast],
        fallback: Option<&[View]>,
        scope: &Scope,
        loc: Option<Location>,
    ) -> Result<Vec<i32>> {
        if loc.is_some() && scope.component_call().is_none() {
            return Err(error(format!("slot {name} must be inside a component"), loc));
        }
        let slots = scope.slots_in_scope();
        let Some((slots, (parameters, body, binding_loc))) = slots.and_then(|s| {
            let binding = s.bindings.get(name).map(|b| (b.parameters.clone(), b.body.clone(), b.loc));
            binding.map(|b| (s, b))
        }) else {
            let Some(fallback) = fallback else {
                if let Some((component, call)) = scope.component_call() {
                    return Err(error(format!("missing slot {name} for {}", component.name), Some(*call)));
                }
                return Err(error(format!("missing slot {name}"), loc));
            };
            return self.views(fallback, scope);
        };
        self.spend(arguments.len(), Some(binding_loc))?;
        self.expansion("slot", name, Some(binding_loc))?;
        slots.unused.borrow_mut().remove(name);
        if parameters.len() != arguments.len() {
            return Err(error(format!("slot {name} takes {} parameters", arguments.len()), Some(binding_loc)));
        }
        if arguments.is_empty() && slots.scope.local_count() == scope.local_count() {
            return self.views(&body, &slots.scope);
        }
        let inner = slots.scope.child();
        inner.set_local_count(scope.local_count());
        for (parameter, argument) in parameters.iter().zip(arguments) {
            inner.set_param(parameter, argument.clone(), scope.clone());
        }
        self.views(&body, &inner)
    }

    fn static_repeat_bound(&self, items: &Ast, scope: &Scope) -> Option<bool> {
        let mut in_func = false;
        let mut pending: Vec<(&Ast, i32, Option<&[String]>, &[PureBinding])> = vec![(items, scope.module(), None, &[])];
        for _ in 0..4096 {
            let Some((items, module, params, lets)) = pending.pop() else { return Some(in_func) };
            match items {
                Ast::List(_) | Ast::Record(_) => {}
                Ast::Ternary(_, yes, no) => pending.extend([(&**yes, module, params, lets), (no, module, params, lets)]),
                Ast::Ident(name, _) => {
                    let index = lets.iter().rposition(|binding| binding.name == *name)?;
                    pending.push((&lets[index].value, module, params, &lets[..index]));
                }
                Ast::Call(name, args, loc) => {
                    let is_closure = match params {
                        Some(params) => params.contains(name),
                        None => self.closure(&Ast::Ident(name.clone(), *loc), scope).is_some(),
                    };
                    if is_closure {
                        return None;
                    }
                    let symbol = self.symbol(name, module);
                    if let Some(function) = self.pure_declaration(&symbol) {
                        let lets = self.file.func_bindings.get(&symbol).map_or(&[][..], |bindings| bindings);
                        pending.push((&function.body, self.origin(&symbol), Some(&function.params), lets));
                        in_func = true;
                        continue;
                    }
                    match (name.as_str(), args.len()) {
                        ("slice", 3)
                            if matches!(
                                (&args[1], &args[2]),
                                (Ast::Literal(Value::Int(_)), Ast::Literal(Value::Int(_)))
                            ) => {}
                        ("slice", 3) | ("filter" | "sortBy" | "map", 2) => {
                            pending.push((&args[0], module, params, lets));
                        }
                        _ => return None,
                    }
                }
                _ => return None,
            }
        }
        None
    }

    fn check_bound(&self, kind: NodeKind, value: &PropValue, e: &Ast, scope: &Scope, loc: Location) -> Result<()> {
        let PropValue::Binding(slot) = value else { return Ok(()) };
        if scope.has_params() {
            return Ok(());
        }
        let Some(LoomType::Named(name)) = self.file.state.get(*slot as usize)
            .and_then(|state| self.file.state_types.get(&state.0)).map(LoomType::unwrapped) else { return Ok(()) };
        let (expected, wrong): (_, &[&str]) = match kind {
            NodeKind::Toggle | NodeKind::CheckBox | NodeKind::RadioButton => {
                ("bool", &["string", "int", "double", "number"])
            }
            NodeKind::TextField | NodeKind::SearchField | NodeKind::TokenField | NodeKind::CodeField => {
                ("string", &["bool", "int", "double", "number"])
            }
            NodeKind::Slider | NodeKind::Segments | NodeKind::Hscroll => ("number", &["bool", "string"]),
            _ => return Ok(()),
        };
        if wrong.contains(&name.as_str()) {
            return Err(error(format!("expected {expected}, got {name}"), location_of(e).or(Some(loc))));
        }
        Ok(())
    }

    fn bound_type(&self, props: &[Prop]) -> Option<LoomType> {
        let bound = props.iter().find_map(|p| match (p.key, &p.value) {
            (PropKey::Binding, PropValue::Binding(slot)) => Some(*slot),
            (PropKey::ScrollBinding, PropValue::Constant(Value::Int(slot))) => Some(*slot as i32),
            _ => None,
        })?;
        let (name, _, loc) = self.file.state.get(bound as usize)?;
        let ty = self.type_of(&Ast::Ident(name.clone(), *loc), &Scope::root(0), 0);
        (ty != LoomType::Unknown).then_some(ty)
    }

    pub(super) fn action_prop(
        &mut self,
        key: PropKey,
        stmts: &[Stmt],
        scope: &Scope,
        exclusive: bool,
        props: &mut Vec<Prop>,
    ) -> Result<()> {
        let point_names = super::modifiers::point_names(key);
        let free = if point_names.is_empty() {
            BTreeSet::new()
        } else {
            self.free_menu_point_names(stmts, scope, point_names)?
        };
        if free.is_empty() {
            let action_scope = self.action_scope(key, scope);
            if key == PropKey::OnChange && self.enriches_locals() {
                action_scope.set_type("newValue", self.bound_type(props));
            }
            let action = self.action(stmts, &action_scope, exclusive)?;
            props.push(Prop::new(key, PropValue::Action(action)));
            return Ok(());
        }
        let inner = self.action_scope(key, scope);
        let base = inner.local_count();
        let inner = if matches!(key, PropKey::OnHover | PropKey::OnDrag) { inner } else { scope.child() };
        for (i, name) in point_names.iter().enumerate() {
            if free.contains(*name) {
                inner.set_local(name, base + i as i32);
            }
        }
        if self.enriches_locals() {
            for name in point_names.iter().filter(|name| free.contains(**name)) {
                let ty = if *name == "modifiers" {
                    super::modifiers::modifiers_type()
                } else if *name == "segment" {
                    LoomType::Named("int".into())
                } else if *name == "button" {
                    LoomType::Named("string".into())
                } else {
                    LoomType::Named("double".into())
                };
                inner.set_type(name, Some(ty));
            }
        }
        inner.set_local_count(base + point_names.len() as i32);
        let action = self.action(stmts, &inner, exclusive)?;
        props.push(Prop::new(key, PropValue::Action(action)));
        let point = match key {
            PropKey::OnMenu => PropKey::MenuPoint,
            PropKey::OnHover => PropKey::HoverPoint,
            PropKey::OnDrag => PropKey::DragButton,
            _ => PropKey::TapPoint,
        };
        props.push(Prop::new(point, PropValue::Constant(Value::Bool(true))));
        Ok(())
    }

    fn free_menu_point_names(
        &mut self,
        stmts: &[Stmt],
        scope: &Scope,
        point_names: &[&str],
    ) -> Result<BTreeSet<String>> {
        let mut found = BTreeSet::new();
        collect_free(point_names, stmts, &HashSet::new(), &mut found);
        let mut free = BTreeSet::new();
        for name in found {
            if scope.lookup_local(&name).is_some() || scope.lookup_param(&name).is_some() {
                continue;
            }
            if scope.module() == 0 && self.slots.contains_key(&name) {
                continue;
            }
            let mut scratch = Vec::new();
            if self.emit_module_constant(&name, scope, &mut scratch).unwrap_or(false) {
                continue;
            }
            free.insert(name);
        }
        Ok(free)
    }

    fn plain_rows(&self, items: &Ast, scope: &Scope) -> bool {
        if self.loop_identity_of(items, scope) == LoopIdentity::Position {
            return true;
        }
        let Ast::Ident(name, _) = items else { return false };
        scope.lookup_local(name).is_none()
            && scope.lookup_param(name).is_none()
            && self.file.state.iter().any(|(state, value, _)| {
                state == name
                    && matches!(value, Ast::List(elements) if !elements.is_empty() && literal_identity(elements) == LoopIdentity::Position)
            })
    }

    fn loop_identity(&self, items: &Ast, scope: &Scope, reorderable: bool) -> LoopIdentity {
        let identity = self.loop_identity_of(items, scope);
        if !reorderable {
            return identity;
        }
        match identity {
            LoopIdentity::Field(_) | LoopIdentity::IdOrKey => identity,
            LoopIdentity::Dynamic | LoopIdentity::Reorderable => LoopIdentity::Reorderable,
            LoopIdentity::Position | LoopIdentity::Records | LoopIdentity::Value => LoopIdentity::Value,
        }
    }

    fn loop_identity_of(&self, items: &Ast, scope: &Scope) -> LoopIdentity {
        match items {
            Ast::List(elements) if !elements.is_empty() => {
                let identity = literal_identity(elements);
                if identity != LoopIdentity::Dynamic {
                    return identity;
                }
            }
            Ast::Call(name, _, _) if name == "range" => return LoopIdentity::Position,
            _ => {}
        }
        let ty = self.type_of(items, scope, 0);
        match ty.unwrapped() {
            LoomType::Dictionary(_, _) => return LoopIdentity::Field("key".into()),
            LoomType::Named(name)
                if self
                    .file
                    .types
                    .get(name)
                    .map_or(name == "record", |decl| matches!(decl.shape, TypeShape::Record(_))) =>
            {
                return LoopIdentity::Field("key".into());
            }
            _ => {}
        }
        let Some(LoomType::Named(name)) = ty.element().map(|e| e.unwrapped()) else { return LoopIdentity::Dynamic };
        if let Some(declaration) = self.file.types.get(name) {
            let TypeShape::Record(fields) = &declaration.shape else { return LoopIdentity::Position };
            if matches!(fields.get("id"), Some(LoomType::Optional(_))) && fields.contains_key("key") {
                return LoopIdentity::IdOrKey;
            }
            return IDENTITY_FIELDS
                .iter()
                .find(|f| fields.contains_key(**f))
                .map_or(LoopIdentity::Records, |f| LoopIdentity::Field((*f).into()));
        }
        if SCALAR_ELEMENT_TYPES.contains(&name.as_str()) { LoopIdentity::Position } else { LoopIdentity::Dynamic }
    }

    fn positional_record_warning(
        &self,
        identity: &LoopIdentity,
        item: &str,
        local: i32,
        children: &[i32],
        loc: Location,
    ) -> Option<CompileError> {
        match identity {
            LoopIdentity::Field(_)
            | LoopIdentity::IdOrKey
            | LoopIdentity::Position
            | LoopIdentity::Reorderable
            | LoopIdentity::Value => {
                return None;
            }
            LoopIdentity::Records => {}
            LoopIdentity::Dynamic => {
                let reads = self.fields_read(local, children);
                if reads.is_empty() || IDENTITY_FIELDS.iter().any(|f| reads.contains(*f)) {
                    return None;
                }
            }
        }
        if !self.moves_or_animates(children) {
            return None;
        }
        let mut warning = error(
            format!(
                "for {item} in …: records without an id field are keyed by position, and these rows move or animate. Add `key {item}.<field>` with a field that stays the same while the row's values change, or `for {item}, i in … key i` to keep keying by position."
            ),
            Some(loc),
        );
        warning.strict = true;
        Some(warning)
    }

    fn append_loop_key_warning(&mut self, warning: CompileError) {
        let duplicate = self
            .warnings
            .iter()
            .any(|w| w.strict && w.line == warning.line && w.column == warning.column && w.file == warning.file);
        if !duplicate {
            self.warnings.push(warning);
        }
    }

    fn subtree_nodes(&self, roots: &[i32]) -> Vec<&Node> {
        let mut out = Vec::new();
        let mut pending = roots.to_vec();
        let mut seen = HashSet::new();
        while let Some(index) = pending.pop() {
            if index < 0 || index as usize >= self.nodes.len() || !seen.insert(index) {
                continue;
            }
            let node = &self.nodes[index as usize];
            out.push(node);
            pending.extend(&node.children);
        }
        out
    }

    fn fields_read(&self, local: i32, roots: &[i32]) -> HashSet<String> {
        let mut fields = HashSet::new();
        for node in self.subtree_nodes(roots) {
            for prop in &node.props {
                let PropValue::Expr(x) = prop.value else { continue };
                let Some(expr) = self.exprs.get(x as usize) else { continue };
                let code = &expr.code;
                for (i, instruction) in code.iter().enumerate() {
                    match instruction {
                        Instr::LocalField(l, name) if *l == local => {
                            fields.insert(name.to_string());
                        }
                        Instr::Local(l) if *l == local => {
                            if let Some(Instr::Field(name)) = code.get(i + 1) {
                                fields.insert(name.to_string());
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        fields
    }

    fn moves_or_animates(&self, roots: &[i32]) -> bool {
        use PropKey::*;
        self.subtree_nodes(roots).iter().any(|node| {
            node.props.iter().any(|prop| {
                if !matches!(prop.key, OffsetX | OffsetY | Animation | Transition | Keyframes | MatchedGeometry) {
                    return false;
                }
                match &prop.value {
                    PropValue::Constant(v) => {
                        *v != crate::Value::Null && *v != crate::Value::Int(0) && *v != crate::Value::Double(0.0)
                    }
                    _ => true,
                }
            })
        })
    }
}

fn code_fill() -> String {
    ColorRef::Alpha(Box::new(ColorRef::Token("secondary".into())), 0.12).string()
}

fn loop_may_repeat(items: &Ast) -> bool {
    match items {
        Ast::List(elements) => elements.len() > 1,
        Ast::Ternary(_, a, b) => loop_may_repeat(a) && loop_may_repeat(b),
        Ast::Call(name, args, _) => match (name.as_str(), args.as_slice()) {
            ("range", [Ast::Literal(Value::Int(n))]) => *n > 1,
            ("range", [Ast::Literal(Value::Int(a)), Ast::Literal(Value::Int(b)), ..])
            | ("slice", [_, Ast::Literal(Value::Int(a)), Ast::Literal(Value::Int(b))]) => b.saturating_sub(*a) > 1,
            _ => false,
        },
        _ => true,
    }
}

fn plain_item_field(key: &Ast, item: &str) -> bool {
    match key {
        Ast::Field(base, field, _) => match base.as_ref() {
            Ast::Ident(name, _) => name == item && !matches!(&**field, "count" | "isEmpty" | "upper" | "lower"),
            other => plain_item_field(other, item),
        },
        _ => false,
    }
}

fn blank_field_key(key: &Ast, item: &str, index: Option<&str>) -> bool {
    let Ast::Interpolation(parts) = key else { return plain_item_field(key, item) };
    let names: Vec<&str> = [Some(item), index].into_iter().flatten().collect();
    let mut used = BTreeSet::new();
    for part in parts.iter().filter(|part| !plain_item_field(part, item)) {
        collect_free_expr(&names, part, &HashSet::new(), &mut used);
    }
    used.is_empty() && parts.iter().any(|part| plain_item_field(part, item))
}

fn literal_identity(elements: &[Ast]) -> LoopIdentity {
    let mut common: Option<HashSet<String>> = None;
    let mut records = 0;
    for element in elements {
        match element {
            Ast::Record(pairs) => {
                records += 1;
                let names: HashSet<String> = pairs.iter().map(|p| p.0.clone()).collect();
                common = Some(match common {
                    Some(c) => c.intersection(&names).cloned().collect(),
                    None => names,
                });
            }
            Ast::Literal(_) | Ast::Interpolation(_) => {}
            _ => return LoopIdentity::Dynamic,
        }
    }
    if records == 0 {
        return LoopIdentity::Position;
    }
    let (true, Some(common)) = (records == elements.len(), common) else { return LoopIdentity::Dynamic };
    IDENTITY_FIELDS
        .iter()
        .find(|f| common.contains(**f))
        .map_or(LoopIdentity::Records, |f| LoopIdentity::Field((*f).into()))
}

fn default_loop_key(identity: &LoopIdentity, item: &str, index: &str, loc: Location) -> Ast {
    let element = || Ast::Ident(item.into(), loc);
    let position = || Ast::Ident(index.into(), loc);
    let field = |name: &str| Ast::Field(Box::new(element()), name.into(), None);
    let coalesce = |a: Ast, b: Ast| Ast::Binary(BinaryOp::Coalesce, Box::new(a), Box::new(b));
    match identity {
        LoopIdentity::Field(name) => field(name),
        LoopIdentity::IdOrKey => coalesce(field("id"), field("key")),
        LoopIdentity::Position | LoopIdentity::Records => position(),
        LoopIdentity::Dynamic => coalesce(field("id"), coalesce(field("key"), position())),
        LoopIdentity::Reorderable => coalesce(field("id"), coalesce(field("key"), element())),
        LoopIdentity::Value => element(),
    }
}

fn check_tap_point(kind: NodeKind, props: &[Prop], loc: Location) -> Result<()> {
    use NodeKind::*;
    if matches!(kind, TextField | SearchField | CodeField | TokenField | Segments)
        && props.iter().any(|p| p.key == PropKey::TapPoint)
    {
        return Err(error(
            format!(
                "the .onTap of a {} gets no pointer position (x, y, rootX, rootY); read the position on a view around it",
                kind.name()
            ),
            Some(loc),
        ));
    }
    Ok(())
}

fn check_secret_field(kind: NodeKind, props: &[Prop], loc: Location) -> Result<()> {
    if !props.iter().any(|p| p.key == PropKey::SecretField) {
        return Ok(());
    }
    if kind != NodeKind::TextField && kind != NodeKind::CodeField {
        return Err(error(
            format!(".secretField belongs on a TextField or a CodeField, not on a {}", kind.name()),
            Some(loc),
        ));
    }
    if props.iter().any(|p| p.key == PropKey::Binding) {
        return Err(error(
            format!(".secretField keeps the text out of state: leave out text: / code: on this {}", kind.name()),
            Some(loc),
        ));
    }
    Ok(())
}

fn check_secret_text(kind: NodeKind, props: &[Prop], loc: Location) -> Result<()> {
    if !props.iter().any(|p| p.key == PropKey::SecretText) {
        return Ok(());
    }
    if kind != NodeKind::Text {
        return Err(error(format!(".secretText belongs on a Text, not on a {}", kind.name()), Some(loc)));
    }
    for key in [PropKey::Selectable, PropKey::Markdown, PropKey::Spans] {
        if props.iter().any(|p| p.key == key) {
            return Err(error(
                format!(".secretText draws the host's plain text: leave out .{} on this Text", key.name()),
                Some(loc),
            ));
        }
    }
    Ok(())
}

fn check_scroll_insets(kind: NodeKind, props: &[Prop], loc: Location) -> Result<()> {
    for key in [PropKey::ContentInsets, PropKey::ScrollerInsets] {
        if props.iter().any(|p| p.key == key) && kind != NodeKind::Scroll {
            return Err(error(
                format!(".{} belongs on a vertical ScrollView, not on a {}", key.name(), kind.name()),
                Some(loc),
            ));
        }
    }
    Ok(())
}

pub(super) use super::modifiers::{argument_action_key, color_modifier, titled_button_style, unknown_action_argument};

fn element_labels(kind: NodeKind) -> &'static [&'static str] {
    use NodeKind as K;
    match kind {
        K::TextField => &["text"],
        K::SearchField => &["text", "chrome"],
        K::TokenField => &["text", "chrome", "tokens", "failed"],
        K::Slider => &["value"],
        K::Toggle | K::RadioButton => &["isOn"],
        K::CheckBox => &["isOn", "mixed"],
        K::CodeField => &["code", "chrome", "count"],
        K::Vstack | K::Hstack | K::Zstack => &["alignment"],
        K::Hscroll => &["reveal", "offset", "wheel"],
        K::Scroll => &["offset"],
        K::Media => &["state"],
        K::FireTimer => &["deadline", "timeout", "colors", "disc", "paused", "sparksWhilePaused"],
        K::ColorPicker => &["color"],
        K::TimePicker => &["time"],
        K::PieChart => &["items"],
        K::KeyEntry => &["text", "selection"],
        K::Waveform => &["from", "to", "outside", "played"],
        _ => &[],
    }
}
