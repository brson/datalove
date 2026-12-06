//! Frame layout computation.
//!
//! Computes byte offsets for values and slots within a frame buffer,
//! respecting alignment requirements from type descriptors, and for what only
//! the interpreter keeps in a frame.

use rmx::prelude::*;
use std::rc::Rc;

use bct::lookup::LookupMap;

use datalove_rtdt::TyDesc;
use datalove_datafun_ir::frame_layout::{FrameLayout, SlotLayout};
use datalove_datafun_ir::layout::align_up;
use datalove_datafun_ir::{CursorKind, DescriptorEntry, IrCodeUnit, IrType, ParamId, ParamMode, SlotId, ValueId};

use crate::bytecode::BcFunction;
use crate::dispatch::FuncIdentity;
use crate::tydesc::IrTyDescTable;

/// Layout information for a function/unit frame.
///
/// Maps ValueId/SlotId to byte offsets within the frame. Everything a frame can
/// be told from its code unit alone lives here, so that entering the function
/// reads it rather than working it out again.
///
/// The offsets of values, slots and tracking bytes are
/// `ir::frame_layout::FrameLayout`'s, the layout compiled code uses, flattened
/// for the interpreter to read, with the descriptors the interpreter needs
/// beside them. After that layout's bytes comes an extension that is the
/// interpreter's alone, which compiled code neither has nor sees:
///
/// - the parameters, a pointer each at the caller's data, so that the
///   arguments are a slice of the frame; what describes each is its type's
///   descriptor, or for a dynamic one its table entry;
/// - a copy of each small owned parameter of a copied type, which its pointer
///   points at, so that reading it is one load;
/// - the descriptor handed over for each type parameter, the descriptor
///   table, and the shadow stack's position on entry;
/// - where liveness is kept, a byte per value, slot and parameter.
///
/// So a frame is its bytes, and nothing about one lives anywhere else.
/// What describes a parameter.
#[derive(Clone, Copy)]
pub enum ParamDesc {
    /// The callee's own descriptor for its type.
    Static(*const TyDesc),
    /// The descriptor table entry at this frame offset, for a dynamic type.
    Table(u32),
}

pub struct IrLayout {
    /// Offset for each ValueId.
    pub value_offsets: Vec<u32>,
    /// TyDesc for each ValueId.
    pub value_tydescs: Vec<*const TyDesc>,
    /// Offset for each SlotId.
    pub slot_offsets: Vec<u32>,
    /// TyDesc for each SlotId.
    pub slot_tydescs: Vec<*const TyDesc>,
    /// TyDesc for each parameter, as the callee's own signature describes it,
    /// or null for a dynamic one, which its table entry describes.
    pub param_tydescs: Vec<*const TyDesc>,
    /// For each parameter of a dynamic type, the descriptor table entry that
    /// describes it.
    pub param_entries: Vec<Option<u32>>,
    /// For each parameter, where its pointer is and what describes it, as one
    /// lookup for the frame's accessors.
    pub param_places: Vec<(u32, ParamDesc)>,
    /// TyDesc for what the function returns. `None` for a script unit.
    pub return_tydesc: Option<*const TyDesc>,
    /// How each parameter is passed. Empty for a script unit.
    pub param_modes: Vec<ParamMode>,
    /// Whether each argument is moved into the call, so that the caller has to
    /// stop owning it: an `in` parameter of a type that is not copied.
    ///
    /// Asked at every call, and walking the type to find out was a visible part
    /// of a call's cost, so it is answered once per body here.
    pub param_moves: Vec<bool>,
    /// The tracking byte of each slot the analysis could not make precise.
    pub slot_tracking: Vec<Option<u32>>,
    /// Whether each slot's type is copied, and so owns nothing to destroy.
    ///
    /// An untracked slot of such a type may hold nothing at all: the analysis
    /// does not track it because destroying it does nothing either way. The
    /// frame's debug checks need to know which those are.
    pub slot_is_copy: Vec<bool>,
    /// Whether each value's type is copied, for the frame's debug checks: a
    /// move of one copies it, and leaves it to be read again.
    pub value_is_copy: Vec<bool>,
    /// Whether each parameter's type is copied, as `value_is_copy`.
    pub param_is_copy: Vec<bool>,
    /// Which cursor each slot of a cursor type holds, which the cursor
    /// instructions dispatch on.
    pub slot_cursor_kinds: Vec<Option<CursorKind>>,
    /// The tracking byte of each `out` parameter.
    pub param_tracking: Vec<Option<u32>>,
    /// Where each parameter's pointer is, at the argument. Consecutive, so
    /// that the parameters are a `[*mut u8]` from the first.
    pub param_offsets: Vec<u32>,
    /// For each parameter the frame keeps a copy of, where the copy goes and
    /// its size: an owned parameter of a small copied type, whose pointer
    /// points at the copy rather than into the caller's frame, so that a read
    /// of it is one load rather than two. Nothing can tell: the callee owns
    /// the argument, and the caller's original, being a copied type, is
    /// untouched either way.
    pub param_copies: Vec<Option<(u32, u32)>>,
    /// Where the descriptors handed over for the function's type parameters
    /// go, and how many.
    pub type_param_offset: u32,
    pub type_param_count: u32,
    /// Where the descriptor table's words start, and what fills each.
    pub table_offset: u32,
    pub table: Vec<TableEntry>,
    /// Where each type is in the table.
    pub table_index: datalove_datafun_ir::TableIndex,
    /// The type parameter descriptors of the last call, and the table they
    /// filled, so that a call at the same binding copies the table rather
    /// than building it: a cache of one, as compiled code keeps.
    pub table_cache: std::cell::RefCell<(Vec<*const TyDesc>, Vec<*const TyDesc>)>,
    /// Where the shadow stack's top and limit on entry are kept, for a
    /// function that takes space on it.
    pub shadow_mark_offset: Option<u32>,
    /// Each value and slot of a dynamic type, as its frame offset and its
    /// type's descriptor table entry. Its frame bytes are a pointer, set on
    /// entry to space on the shadow stack its descriptor sizes.
    pub dynamic_places: Vec<(u32, u32)>,
    /// For each value of a dynamic type, the descriptor table entry that
    /// describes it, and for each reference to one, the entry that describes
    /// what it points at. Any other value is described by its static type.
    pub value_entries: Vec<Option<u32>>,
    /// For each reference to a static type, the descriptor of what it points
    /// at; null for any other value. A reference's own descriptor is opaque
    /// bytes, as every engine has it.
    pub value_referents: Vec<*const TyDesc>,
    /// For each slot of a dynamic type, the descriptor table entry that
    /// describes it.
    pub slot_entries: Vec<Option<u32>>,
    /// Where the view a `TensorIndexRef` makes of a rank 2 or higher tensor's
    /// row is built, for each value one is a reference to: in the frame, so it
    /// lasts as long as a reference can, which is the frame, and costs nothing
    /// to make again.
    pub tensor_view_offsets: Vec<Option<u32>>,
    /// Where the liveness bytes start, if this frame keeps them: one per value,
    /// then one per slot, then one per parameter.
    pub liveness_offset: Option<u32>,
    /// Whether this is a script unit's frame, whose untracked bindings say
    /// from their liveness bytes whether they hold anything.
    pub is_script: bool,
    /// The body lowered to bytecode, once something has asked for it, with
    /// the address of the body it was lowered from.
    ///
    /// The address is checked on the way out, so that a body replaced under
    /// the same layout -- which the cache keys by identity and value counts,
    /// not by body -- is lowered again rather than run as the old one.
    pub(crate) bytecode: std::cell::OnceCell<(usize, Rc<BcFunction>)>,
    /// Where the tracking bytes start, and how many there are.
    pub tracking_offset: u32,
    pub tracking_count: u32,
    /// Total frame size, the extension included.
    pub frame_size: u32,
    /// Frame alignment.
    pub frame_align: u32,
}

/// What fills one entry of a descriptor table on entry.
#[derive(Clone, Debug)]
pub enum TableEntry {
    /// The descriptor handed over for this type parameter.
    Param(u32),
    /// This template, instantiated against the entries named, which come
    /// before it.
    Template(*const TyDesc, Vec<u32>),
}

/// What a layout is for, beyond its types: what the extension holds.
pub struct LayoutExtras<'a> {
    /// How many type parameters the function was declared with.
    pub type_param_count: u32,
    /// The function's descriptor table; see `FunctionContext::descriptor_table`.
    pub descriptor_table: &'a [datalove_datafun_ir::DescriptorEntry],
    /// The reference values that point at a tensor view the frame holds.
    pub tensor_views: &'a [ValueId],
    /// Whether the frame keeps liveness bytes.
    pub keep_liveness: bool,
    /// Whether the frame is a script unit's.
    pub is_script: bool,
    /// How each parameter is passed; empty if not known, as for a script.
    pub param_modes: &'a [ParamMode],
}

impl IrLayout {
    /// Compute layout from IrType arrays.
    pub fn compute(
        value_types: &[IrType],
        slot_types: &[IrType],
        param_types: &[IrType],
        tracked_slots: &[SlotId],
        tracked_params: &[ParamId],
        return_type: Option<&IrType>,
        extras: LayoutExtras,
        tydesc_table: &mut IrTyDescTable,
    ) -> Self {
        let frame = FrameLayout::compute(
            param_types, value_types, slot_types, tracked_slots, tracked_params);

        // The interpreter reads and writes a value by its descriptor's size, so
        // the descriptor has to agree with the layout the offsets came from.
        //
        // A value of a dynamic type has none: its frame bytes are a pointer,
        // and its descriptor is its table entry. Null says so to the frame's
        // accessors.
        let mut described = |types: &[IrType], places: &[SlotLayout]| -> Vec<*const TyDesc> {
            types.iter().zip(places).map(|(ty, place)| {
                // A reference to a dynamic type is a pointer, described as
                // any reference is: a word, plainly copied. What it points at
                // is its table entry's to say.
                if ty.is_dynamic() && !matches!(ty, IrType::Ref(_)) {
                    return std::ptr::null();
                }
                let tydesc = tydesc_table.get_or_create(ty);
                let (size, align) = unsafe { ((*tydesc).size, (*tydesc).align) };
                assert_eq!((size, align), (place.size, place.align),
                    "the descriptor of {:?} disagrees with its frame layout", ty);
                tydesc
            }).collect()
        };
        let value_tydescs = described(value_types, &frame.values);
        let slot_tydescs = described(slot_types, &frame.slots);

        // A dynamic parameter or return is described at run time, by its table
        // entry or the caller's destination; null says so.
        let static_tydesc = |table: &mut IrTyDescTable, ty: &IrType| {
            if ty.is_dynamic() { std::ptr::null() } else { table.get_or_create(ty) }
        };
        let param_tydescs: Vec<*const TyDesc> = param_types.iter()
            .map(|ty| static_tydesc(tydesc_table, ty))
            .collect();
        let return_tydesc = return_type.map(|ty| static_tydesc(tydesc_table, ty));

        let table_index = datalove_datafun_ir::TableIndex::new(extras.descriptor_table);
        let entry_of = |ty: &IrType| -> u32 {
            match table_index.entry(ty) {
                Some(i) => i,
                None => panic!("{ty} is not in the descriptor table"),
            }
        };
        let param_entries: Vec<Option<u32>> = param_types.iter().map(|ty| ty.is_dynamic().then(|| entry_of(ty))).collect();
        let dynamic_places: Vec<(u32, u32)> = value_types.iter().zip(&frame.values)
            .chain(slot_types.iter().zip(&frame.slots))
            .filter(|(ty, _)| ty.is_dynamic() && !matches!(ty, IrType::Ref(_)))
            .map(|(ty, place)| (place.offset, entry_of(ty)))
            .collect();
        let table: Vec<TableEntry> = extras.descriptor_table.iter()
            .map(|entry| match entry {
                DescriptorEntry::Param(i) => TableEntry::Param(*i),
                DescriptorEntry::Built { template, args } => {
                    TableEntry::Template(tydesc_table.get_or_create(template), args.C())
                }
            })
            .collect();

        // The extension, after the shared layout: the words first, then the
        // liveness bytes.
        const WORD: u32 = std::mem::size_of::<usize>() as u32;
        let mut offset = align_up(frame.frame_size, WORD);
        let param_offsets: Vec<u32> = (0..param_types.len() as u32).map(|i| offset + i * WORD).collect();
        offset += param_types.len() as u32 * WORD;
        let param_copies: Vec<Option<(u32, u32)>> = param_types.iter().enumerate().map(|(i, ty)| {
            let size = datalove_datafun_ir::layout::layout_of(ty).size;
            let copied = extras.param_modes.get(i) == Some(&ParamMode::In) && ty.is_copy()
                && size > 0 && size <= WORD;
            copied.then(|| {
                let at = offset;
                offset += WORD;
                (at, size)
            })
        }).collect();
        let type_param_offset = offset;
        offset += extras.type_param_count * WORD;
        let table_offset = offset;
        offset += table.len() as u32 * WORD;
        let shadow_mark_offset = (!dynamic_places.is_empty()).then(|| {
            let at = offset;
            offset += 2 * WORD;
            at
        });
        // A reference is described by what it points at.
        let entry_describing = |ty: &IrType| match ty {
            IrType::Ref(inner) if inner.is_dynamic() => Some(entry_of(inner)),
            IrType::Ref(_) => None,
            _ => ty.is_dynamic().then(|| entry_of(ty)),
        };
        let value_entries = value_types.iter().map(entry_describing).collect();
        let value_referents = value_types.iter()
            .map(|ty| match ty {
                IrType::Ref(inner) if !inner.is_dynamic() => tydesc_table.get_or_create(inner),
                _ => std::ptr::null(),
            })
            .collect();
        let slot_entries = slot_types.iter().map(entry_describing).collect();
        let mut tensor_view_offsets = vec![None; value_types.len()];
        for id in extras.tensor_views {
            tensor_view_offsets[id.0 as usize] = Some(offset);
            offset += align_up(std::mem::size_of::<datalove_rtdt::Tensor>() as u32, WORD);
        }
        let liveness_offset = extras.keep_liveness.then_some(offset);
        if extras.keep_liveness {
            offset += (value_types.len() + slot_types.len() + param_types.len()) as u32;
        }
        let frame_align = frame.frame_align.max(WORD);
        let frame_size = align_up(offset, frame_align);

        Self {
            value_offsets: frame.values.iter().map(|v| v.offset).collect(),
            value_tydescs,
            slot_offsets: frame.slots.iter().map(|s| s.offset).collect(),
            slot_tydescs,
            param_places: param_offsets.iter().zip(&param_tydescs).zip(&param_entries)
                .map(|((&offset, &tydesc), entry)| (offset, match entry {
                    Some(e) => ParamDesc::Table(table_offset + e * WORD),
                    None => ParamDesc::Static(tydesc),
                }))
                .collect(),
            param_tydescs,
            param_entries,
            return_tydesc,
            param_modes: Vec::new(),
            param_moves: Vec::new(),
            slot_tracking: frame.slots.iter().map(|s| s.tracking_byte).collect(),
            slot_is_copy: slot_types.iter().map(|ty| ty.is_copy()).collect(),
            value_is_copy: value_types.iter().map(|ty| ty.is_copy()).collect(),
            param_is_copy: param_types.iter().map(|ty| ty.is_copy()).collect(),
            slot_cursor_kinds: slot_types.iter().map(|ty| match ty {
                IrType::Cursor(kind) => Some(*kind),
                _ => None,
            }).collect(),
            param_tracking: frame.param_tracking.C(),
            param_offsets,
            param_copies,
            type_param_offset,
            type_param_count: extras.type_param_count,
            table_offset,
            table,
            table_index,
            table_cache: Default::default(),
            shadow_mark_offset,
            dynamic_places,
            value_entries,
            value_referents,
            slot_entries,
            tensor_view_offsets,
            liveness_offset,
            is_script: extras.is_script,
            bytecode: std::cell::OnceCell::new(),
            tracking_offset: frame.tracking_offset,
            tracking_count: frame.tracking_count,
            frame_size,
            frame_align,
        }
    }

    /// Compute the layout of a code unit, with what its calls need to know about
    /// its parameters.
    pub fn of_unit(unit: &IrCodeUnit, tydesc_table: &mut IrTyDescTable) -> Self {
        let tensor_views: Vec<ValueId> = unit.blocks.iter()
            .flat_map(|b| &b.instructions)
            .filter_map(|instr| match instr {
                datalove_datafun_ir::Instruction::TensorIndexRef { dest, .. }
                    if matches!(&unit.value_types[dest.0 as usize],
                        IrType::Ref(inner) if matches!(**inner, IrType::Tensor(..))) => Some(*dest),
                _ => None,
            })
            .collect();
        let Some(ctx) = unit.function_context() else {
            // A script frame keeps liveness always: the REPL frees what a unit
            // that failed part way had bound, and later units read and move
            // its bindings.
            let extras = LayoutExtras {
                type_param_count: 0, descriptor_table: &[],
                tensor_views: &tensor_views,
                keep_liveness: true, is_script: true,
                param_modes: &[],
            };
            return Self::compute(
                &unit.value_types, &unit.slot_types, &[], &unit.tracked_slots, &[], None,
                extras, tydesc_table);
        };
        // A function frame keeps liveness in debug builds only, as a check on
        // the ownership analysis.
        let param_modes: Vec<ParamMode> = (0..ctx.param_types.len())
            .map(|i| ctx.param_modes.get(i).copied().unwrap_or(ParamMode::In))
            .collect();
        let extras = LayoutExtras {
            type_param_count: ctx.type_param_count,
            descriptor_table: &ctx.descriptor_table,
            tensor_views: &tensor_views,
            keep_liveness: cfg!(debug_assertions),
            is_script: false,
            param_modes: &param_modes,
        };
        let mut layout = Self::compute(
            &unit.value_types, &unit.slot_types, &ctx.param_types,
            &unit.tracked_slots, &ctx.tracked_params, Some(&ctx.return_type), extras, tydesc_table);
        layout.param_modes = param_modes;
        layout.param_moves = layout.param_modes.iter().zip(&ctx.param_types)
            .map(|(mode, ty)| *mode == ParamMode::In && !ty.is_copy())
            .collect();
        layout
    }
}

/// Frame layouts, computed once per body rather than once per call.
///
/// A layout is a function of a code unit's value and slot types alone, so
/// computing one per call recomputed an identical answer -- four allocations and
/// a type descriptor lookup per value and per slot, in the innermost loop there
/// is.
///
/// Keyed by the function rather than by the body's address, because a
/// `CodeRef::Local` is not a name on its own; this is the same key the JIT
/// remembers a compiled body under. The body a key maps to changes when the
/// interpreter's bodies are all replaced, which empties the cache, and when a
/// script unit's id is given other functions -- a unit run again or removed,
/// or the unit 0 constant evaluation runs every const as -- which forgets
/// those units' entries (`IrInterpreter::forget_unit_bodies`).
#[derive(Default)]
pub struct LayoutCache {
    entries: LookupMap<FuncIdentity, CachedLayout>,
}

struct CachedLayout {
    /// What the layout was computed for, to check that the body has not changed.
    value_count: u32,
    slot_count: u32,
    layout: Rc<IrLayout>,
}

impl LayoutCache {
    /// Create an empty cache.
    pub fn new() -> Self {
        Self::default()
    }

    /// Every layout cached.
    pub(crate) fn layouts(&self) -> impl Iterator<Item = &Rc<IrLayout>> {
        self.entries.values_unordered().map(|entry| &entry.layout)
    }

    /// Forget the layouts of the functions of the script units `units`,
    /// returning them.
    pub fn forget_units(&mut self, units: &[u32]) -> Vec<Rc<IrLayout>> {
        self.entries
            .extract_if_unordered(|key, _| matches!(key, FuncIdentity::Unit { unit, .. } if units.contains(unit)))
            .map(|(_, entry)| entry.layout)
            .collect()
    }

    /// The layout for `unit`, computing it if this is the first call to it.
    pub fn get_or_compute(
        &mut self,
        key: FuncIdentity,
        unit: &IrCodeUnit,
        tydesc_table: &mut IrTyDescTable,
    ) -> Rc<IrLayout> {
        let value_count = unit.value_types.len() as u32;
        let slot_count = unit.slot_types.len() as u32;

        if let Some(entry) = self.entries.get(&key) {
            // Checked in release builds too: a layout used for another body
            // gets the frame's size and offsets wrong, and nothing else would
            // notice. It is how a missed `forget_*` shows itself.
            assert!(
                entry.value_count == value_count && entry.slot_count == slot_count,
                "the body for {key:?} changed under its cached layout");
            return Rc::clone(&entry.layout);
        }

        let layout = Rc::new(IrLayout::of_unit(unit, tydesc_table));
        self.entries.insert(key, CachedLayout {
            value_count,
            slot_count,
            layout: Rc::clone(&layout),
        });
        layout
    }
}
