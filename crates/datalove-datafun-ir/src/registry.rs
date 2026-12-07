//! Function registry for storing compiled IR code units.
//!
//! Split into shareable and per-script components:
//! - `ModuleFunctionRegistry`: shared, immutable after module compilation
//! - `UnitFunctionRegistry`: per-script, grows as units execute
//! - `FunctionRegistry`: combined view

use bct::lookup::{LookupMap, LookupSet};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Arc;
use crate::{CodeRef, IrCodeUnit, CodeUnitId, IrModuleId};

/// One module's code units, by id.
///
/// Held behind an `Arc` by the registry so that rebuilding the registry when
/// one module's IR moves does not rebuild the entry for every function in the
/// world -- see [`ModuleFunctionRegistry`].
pub type ModuleCodeUnits = BTreeMap<CodeUnitId, Arc<IrCodeUnit>>;

/// Registry of module functions, shared across all scripts.
///
/// Immutable after module compilation completes.
///
/// Ordered, because the backends walk it to declare functions and the order
/// they are declared in decides the identifiers and the layout of the object
/// file. A hash map made that order depend on the seed the process started
/// with, so the same input produced different bytes on every run.
///
/// Two levels rather than one map keyed on the pair, because the whole thing
/// is rebuilt whenever any module's IR moves and there is an entry per function
/// in the program. Split by module, a module the edit did not touch is one
/// `Arc` clone rather than one insert per function it declares. Iterating the
/// two levels in order visits the same units in the same order as the pair-keyed
/// map did, which is the part the backends depend on.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ModuleFunctionRegistry {
    /// Behind an `Arc` because the registry is built from IR that is already
    /// owned elsewhere -- the lowered functions, and the assembled module
    /// results -- and copying every instruction to put it here was about a
    /// quarter of what recompiling an unchanged world cost.
    modules: BTreeMap<IrModuleId, Arc<ModuleCodeUnits>>,
}

impl ModuleFunctionRegistry {
    /// Create a new empty registry.
    pub fn new() -> Self {
        Self {
            modules: BTreeMap::new(),
        }
    }

    /// Add a module code unit.
    pub fn add_module_code_unit(&mut self, module_id: IrModuleId, func_id: CodeUnitId, unit: Arc<IrCodeUnit>) {
        Arc::make_mut(self.modules.entry(module_id).or_default()).insert(func_id, unit);
    }

    /// Put a whole module's units in at once.
    ///
    /// The incremental path: the units come out of a memo keyed on the module's
    /// lowering result, so a module that did not change costs a refcount.
    pub fn set_module_code_units(&mut self, module_id: IrModuleId, units: Arc<ModuleCodeUnits>) {
        self.modules.insert(module_id, units);
    }

    /// Get a module code unit by module and function ID.
    pub fn get_module_function_as_unit(&self, module_id: IrModuleId, func_id: CodeUnitId) -> Option<&IrCodeUnit> {
        self.modules.get(&module_id)?.get(&func_id).map(|unit| &**unit)
    }

    /// Get a module code unit by module and function ID, shared.
    pub fn get_module_function(&self, module_id: IrModuleId, func_id: CodeUnitId) -> Option<&Arc<IrCodeUnit>> {
        self.modules.get(&module_id)?.get(&func_id)
    }

    /// Iterate over all module code units.
    pub fn iter_module_code_units(&self) -> impl Iterator<Item = &IrCodeUnit> {
        self.modules.values().flat_map(|units| units.values()).map(|unit| &**unit)
    }

    /// Iterate over all module code units with their IDs.
    pub fn iter_module_code_units_with_ids(&self) -> impl Iterator<Item = ((IrModuleId, CodeUnitId), &IrCodeUnit)> {
        self.modules.iter().flat_map(|(module_id, units)| {
            units.iter().map(move |(func_id, unit)| ((*module_id, *func_id), &**unit))
        })
    }

    /// The functions of this registry that `new`, a recompile of it, does not
    /// run as this one does: those whose body changed or went, and every
    /// function of `new` that calls one, directly or through others.
    ///
    /// What is compiled from a function depends on the bodies of what it
    /// calls too, which it may inline, and whose compiled code it reaches
    /// through cells kept by identity; so a function whose own body did not
    /// change is replaced all the same when a callee's did. A module the
    /// recompile left alone is the same `Arc` in both, and costs a comparison
    /// of pointers; a function, the same.
    ///
    /// `requires` is each module of `new`'s direct requires, riders
    /// included. A module calls only itself and what it requires, directly
    /// or through others, so only the modules that reach a changed one are
    /// read for its callers, and the rest of the world is not; debug builds
    /// check that no call leaves what its module requires.
    pub fn replaced_by(
        &self,
        new: &ModuleFunctionRegistry,
        requires: &LookupMap<IrModuleId, Vec<IrModuleId>>,
    ) -> LookupSet<(IrModuleId, CodeUnitId)> {
        if cfg!(debug_assertions) {
            new.check_calls_within(requires);
        }
        let mut replaced = LookupSet::new();
        for (module, units) in &self.modules {
            let now = new.modules.get(module);
            if now.is_some_and(|now| Arc::ptr_eq(units, now)) {
                continue;
            }
            for (id, unit) in units.iter() {
                let same = now
                    .and_then(|now| now.get(id))
                    .is_some_and(|now| Arc::ptr_eq(unit, now) || **unit == **now);
                if !same {
                    replaced.insert((*module, *id));
                }
            }
        }
        if replaced.is_empty() {
            return replaced;
        }

        let mut required_by: LookupMap<IrModuleId, Vec<IrModuleId>> = LookupMap::new();
        for (module, required) in requires.iter_unordered() {
            for dependency in required {
                required_by.entry(*dependency).or_default().push(*module);
            }
        }
        let mut reach: LookupSet<IrModuleId> = replaced.iter_unordered().map(|(module, _)| *module).collect();
        let mut pending: Vec<IrModuleId> = reach.iter_unordered().copied().collect();
        while let Some(module) = pending.pop() {
            for dependent in required_by.get(&module).into_iter().flatten() {
                if reach.insert(*dependent) {
                    pending.push(*dependent);
                }
            }
        }

        let mut callers: LookupMap<(IrModuleId, CodeUnitId), Vec<(IrModuleId, CodeUnitId)>> = LookupMap::new();
        for module in reach.iter_unordered() {
            for (id, unit) in new.modules.get(module).into_iter().flat_map(|units| units.iter()) {
                let caller = (*module, *id);
                for_each_callee(unit, *module, &mut |callee| callers.entry(callee).or_default().push(caller));
            }
        }
        let mut pending: Vec<_> = replaced.iter_unordered().copied().collect();
        while let Some(callee) = pending.pop() {
            for caller in callers.get(&callee).into_iter().flatten() {
                if replaced.insert(*caller) {
                    pending.push(*caller);
                }
            }
        }
        replaced
    }

    /// Check that every call stays within its module and what that requires,
    /// directly or through others, panicking at one that does not.
    ///
    /// What `replaced_by` takes for granted, to read only the modules that
    /// reach a changed one.
    fn check_calls_within(&self, requires: &LookupMap<IrModuleId, Vec<IrModuleId>>) {
        let mut reaches: LookupMap<IrModuleId, LookupSet<IrModuleId>> = LookupMap::new();
        for (module, units) in &self.modules {
            let within = reaches.entry(*module).or_insert_with(|| {
                let mut within = LookupSet::new();
                let mut pending = vec![*module];
                while let Some(next) = pending.pop() {
                    if within.insert(next) {
                        pending.extend(requires.get(&next).into_iter().flatten().copied());
                    }
                }
                within
            });
            for unit in units.values() {
                for_each_callee(unit, *module, &mut |(callee, id)| assert!(
                    within.contains(&callee),
                    "{}, a function of module {module:?}, calls function {id:?} of module {callee:?}, \
                     which the module does not require",
                    unit.name,
                ));
            }
        }
    }
}

/// Each module function `unit`, a function of `module`, calls, its nested
/// units' calls included; a `Local` reference names one of `module`'s.
fn for_each_callee(unit: &IrCodeUnit, module: IrModuleId, f: &mut impl FnMut((IrModuleId, CodeUnitId))) {
    for block in &unit.blocks {
        for instr in &block.instructions {
            match instr.call_target() {
                Some(CodeRef::Module { module, id }) => f((*module, *id)),
                Some(CodeRef::Local(id)) => f((module, *id)),
                Some(CodeRef::External { .. }) | None => {}
            }
        }
    }
    for nested in &unit.nested_units {
        for_each_callee(nested, module, f);
    }
}

/// Registry of unit functions, per-script.
///
/// **Indexed by unit id, not by where a unit sits**, which is what lets a
/// unit be spliced in or out without moving any other unit's functions. An id
/// with no unit behind it, or behind a unit that did not run, has no
/// functions.
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct UnitFunctionRegistry {
    unit_functions: Vec<Vec<IrCodeUnit>>,
}

impl UnitFunctionRegistry {
    /// Create a new empty registry.
    pub fn new() -> Self {
        Self {
            unit_functions: Vec::new(),
        }
    }

    /// Put unit `unit`'s code units in place of whatever it had.
    ///
    /// A `CodeRef::Local` names a position in one unit's list, so a unit's
    /// functions have to sit at that unit's id and nowhere else.
    pub fn set_unit_code_units(&mut self, unit: u32, units: Vec<IrCodeUnit>) {
        let index = unit as usize;
        if index >= self.unit_functions.len() {
            self.unit_functions.resize_with(index + 1, Vec::new);
        }
        self.unit_functions[index] = units;
    }

    /// Drop unit `unit`'s code units.
    ///
    /// The other half of dropping its frame: an id can be given again, to a
    /// unit put back, and must not find the functions it had.
    pub fn remove_unit(&mut self, unit: u32) {
        if let Some(functions) = self.unit_functions.get_mut(unit as usize) {
            functions.clear();
        }
    }

    /// Drop every unit's code units.
    pub fn clear(&mut self) {
        self.unit_functions.clear();
    }

    /// Look up a code unit from a previous unit.
    pub fn get_external_function_as_unit(&self, unit: u32, func_id: CodeUnitId) -> Option<&IrCodeUnit> {
        let functions = self.unit_functions.get(unit as usize)?;
        functions.iter().find(|f| f.id.0 == func_id.0)
    }

    /// Get all code units from a unit.
    pub fn unit_functions(&self, unit: u32) -> Option<&[IrCodeUnit]> {
        self.unit_functions.get(unit as usize).map(|v| v.as_slice())
    }

    /// An id past every unit registered.
    ///
    /// What a unit run with no id of its own takes: units built by hand and
    /// run one after another, numbered as they come.
    pub fn next_unit(&self) -> u32 {
        self.unit_functions.len() as u32
    }

    /// Iterate over all unit code units.
    pub fn iter_unit_code_units(&self) -> impl Iterator<Item = &IrCodeUnit> {
        self.unit_functions.iter().flat_map(|v| v.iter())
    }
}

/// Combined registry for code units.
///
/// Holds references to both module and unit registries.
#[derive(Clone, Serialize, Deserialize)]
pub struct FunctionRegistry {
    module_registry: Arc<ModuleFunctionRegistry>,
    unit_registry: UnitFunctionRegistry,
}

impl FunctionRegistry {
    /// Create a new empty registry.
    pub fn new() -> Self {
        Self {
            module_registry: Arc::new(ModuleFunctionRegistry::new()),
            unit_registry: UnitFunctionRegistry::new(),
        }
    }

    /// Create a registry with an existing module registry.
    pub fn with_module_registry(module_registry: Arc<ModuleFunctionRegistry>) -> Self {
        Self {
            module_registry,
            unit_registry: UnitFunctionRegistry::new(),
        }
    }

    /// Get a reference to the module registry.
    pub fn module_registry(&self) -> &Arc<ModuleFunctionRegistry> {
        &self.module_registry
    }

    /// Get a mutable reference to the module registry (for initial setup).
    ///
    /// Panics if there are multiple references to the module registry.
    /// The shared module registry itself, for holding on to: a caller that
    /// remembers something it looked up in it can tell the registry has not
    /// been replaced since by comparing this pointer, while holding it keeps
    /// the one it compares against alive.
    pub fn module_registry_arc(&self) -> &Arc<ModuleFunctionRegistry> {
        &self.module_registry
    }

    pub fn module_registry_mut(&mut self) -> &mut ModuleFunctionRegistry {
        Arc::get_mut(&mut self.module_registry)
            .expect("Cannot get mutable reference to shared module registry")
    }

    /// Put a recompiled module registry in place of the one held.
    ///
    /// A script unit names a module function by `CodeRef::Module`, so editing a
    /// module changes nothing the script unit holds and everything about what
    /// that reference lands on. The whole registry is replaced rather than the
    /// edited module's entry, because the numbering is the compilation's to
    /// decide and a registry half from one compilation and half from another
    /// would be nobody's answer.
    pub fn set_module_registry(&mut self, module_registry: Arc<ModuleFunctionRegistry>) {
        self.module_registry = module_registry;
    }

    /// Get a reference to the unit registry.
    pub fn unit_registry(&self) -> &UnitFunctionRegistry {
        &self.unit_registry
    }

    /// Get a mutable reference to the unit registry.
    pub fn unit_registry_mut(&mut self) -> &mut UnitFunctionRegistry {
        &mut self.unit_registry
    }

    /// Add a module code unit.
    pub fn add_module_code_unit(&mut self, module_id: IrModuleId, func_id: CodeUnitId, unit: Arc<IrCodeUnit>) {
        self.module_registry_mut().add_module_code_unit(module_id, func_id, unit);
    }

    /// Put unit `unit`'s code units in place of whatever it had.
    pub fn set_unit_code_units(&mut self, unit: u32, units: Vec<IrCodeUnit>) {
        self.unit_registry.set_unit_code_units(unit, units);
    }

    /// Drop unit `unit`'s code units.
    pub fn remove_unit(&mut self, unit: u32) {
        self.unit_registry.remove_unit(unit);
    }

    /// Drop every unit's code units.
    pub fn clear_units(&mut self) {
        self.unit_registry.clear();
    }

    /// Get a module code unit by module and function ID.
    pub fn get_module_function_as_unit(&self, module_id: IrModuleId, func_id: CodeUnitId) -> Option<&IrCodeUnit> {
        self.module_registry.get_module_function_as_unit(module_id, func_id)
    }

    /// Look up a code unit from a previous unit.
    pub fn get_external_function_as_unit(&self, unit: u32, func_id: CodeUnitId) -> Option<&IrCodeUnit> {
        self.unit_registry.get_external_function_as_unit(unit, func_id)
    }

    /// Get all code units from a unit.
    pub fn unit_functions(&self, unit: u32) -> Option<&[IrCodeUnit]> {
        self.unit_registry.unit_functions(unit)
    }

    /// An id past every unit registered; see [`UnitFunctionRegistry::next_unit`].
    pub fn next_unit(&self) -> u32 {
        self.unit_registry.next_unit()
    }

    /// Iterate over all module code units.
    pub fn iter_module_code_units(&self) -> impl Iterator<Item = &IrCodeUnit> {
        self.module_registry.iter_module_code_units()
    }

    /// Iterate over all module code units with their IDs.
    pub fn iter_module_code_units_with_ids(&self) -> impl Iterator<Item = ((IrModuleId, CodeUnitId), &IrCodeUnit)> {
        self.module_registry.iter_module_code_units_with_ids()
    }

    /// Iterate over all unit code units.
    pub fn iter_unit_code_units(&self) -> impl Iterator<Item = &IrCodeUnit> {
        self.unit_registry.iter_unit_code_units()
    }

    /// Iterate over all code units (modules + units).
    pub fn iter_all_code_units(&self) -> impl Iterator<Item = &IrCodeUnit> {
        self.iter_module_code_units().chain(self.iter_unit_code_units())
    }
}

impl Default for FunctionRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl FunctionRegistry {
    /// Serialize to RON format.
    pub fn to_ron(&self) -> Result<String, ron::Error> {
        let config = ron::ser::PrettyConfig::new()
            .struct_names(true)
            .enumerate_arrays(false);
        ron::ser::to_string_pretty(self, config)
    }

    /// Deserialize from RON format.
    pub fn from_ron(s: &str) -> Result<Self, ron::error::SpannedError> {
        ron::from_str(s)
    }
}

#[cfg(test)]
mod tests {
    use rmx::prelude::*;

    use super::*;
    use crate::{
        BlockId, CodeUnitContext, FunctionContext, Instruction, IrBlock, IrType, SymbolTable,
        Terminator, ValueId,
    };

    /// Function `id`, which calls each of `calls` and returns `tag`, a value
    /// that only tells two versions of it apart.
    fn function(id: u32, calls: &[CodeRef], tag: u32) -> Arc<IrCodeUnit> {
        let instructions = calls.iter()
            .map(|func| Instruction::Call { dest: ValueId(0), func: func.C(), args: Vec::new(), bindings: Vec::new() })
            .collect();
        Arc::new(IrCodeUnit {
            id: CodeUnitId(id),
            name: fmt!("f{id}"),
            blocks: vec![IrBlock {
                id: BlockId(tag),
                params: Vec::new(),
                instructions,
                terminator: Terminator::Return { value: None },
            }],
            value_count: 1,
            slot_count: 0,
            value_types: vec![IrType::Unit],
            slot_types: Vec::new(),
            tracked_slots: Vec::new(),
            const_values: Vec::new(),
            symbols: SymbolTable::new(),
            context: CodeUnitContext::Function(FunctionContext {
                params: Vec::new(),
                param_modes: Vec::new(),
                param_types: Vec::new(),
                return_type: IrType::Unit,
                tracked_params: Vec::new(),
                type_param_count: 0,
                descriptor_table: Vec::new(),
                inline: false,
            }),
            nested_units: Vec::new(),
        })
    }

    /// What the modules of `registry` require: module 1 and module 2 each
    /// require module 0, and module 3, which `a_call_outside_the_requires_is_caught`
    /// adds, requires nothing.
    fn requires() -> LookupMap<IrModuleId, Vec<IrModuleId>> {
        [
            (IrModuleId(0), Vec::new()),
            (IrModuleId(1), vec![IrModuleId(0)]),
            (IrModuleId(2), vec![IrModuleId(0)]),
            (IrModuleId(3), Vec::new()),
        ].into_iter().collect()
    }

    fn module_ref(module: u32, id: u32) -> CodeRef {
        CodeRef::Module { module: IrModuleId(module), id: CodeUnitId(id) }
    }

    /// A registry of three modules: module 0's `f0` that changes with `tag`,
    /// and `f1`, which calls nothing; module 1's `f0`, which calls module
    /// 0's `f0`, and `f1`, which calls that by `Local`; and module 2, which
    /// calls module 0's `f1`, and is the same `Arc` in every registry `base`
    /// is given.
    fn registry(tag: u32, base: &Arc<ModuleCodeUnits>) -> ModuleFunctionRegistry {
        let mut registry = ModuleFunctionRegistry::new();
        registry.set_module_code_units(IrModuleId(0), Arc::new(
            [(CodeUnitId(0), function(0, &[], tag)), (CodeUnitId(1), function(1, &[], 0))].into_iter().collect(),
        ));
        registry.set_module_code_units(IrModuleId(1), Arc::new(
            [
                (CodeUnitId(0), function(0, &[module_ref(0, 0)], 0)),
                (CodeUnitId(1), function(1, &[CodeRef::Local(CodeUnitId(0))], 0)),
            ].into_iter().collect(),
        ));
        registry.set_module_code_units(IrModuleId(2), Arc::clone(base));
        registry
    }

    /// A function whose body changed is replaced, with every function that
    /// calls it, directly or through others, in its module or another; the
    /// rest are not, whether they are the same `Arc` or only equal.
    #[test]
    fn a_change_replaces_its_callers_and_nothing_else() {
        let base: Arc<ModuleCodeUnits> = Arc::new([(CodeUnitId(0), function(0, &[module_ref(0, 1)], 0))].into_iter().collect());
        let old = registry(0, &base);

        assert!(old.replaced_by(&registry(0, &base), &requires()).is_empty(), "an equal recompile replaces nothing");

        let replaced = old.replaced_by(&registry(1, &base), &requires());
        let mut replaced: Vec<_> = replaced.iter_unordered().map(|(m, f)| (m.0, f.0)).collect();
        replaced.sort();
        assert_eq!(replaced, vec![(0, 0), (1, 0), (1, 1)]);
    }

    /// A function the recompile dropped is replaced, and so is its caller.
    #[test]
    fn a_function_gone_is_replaced() {
        let base: Arc<ModuleCodeUnits> = Arc::new([(CodeUnitId(0), function(0, &[module_ref(0, 1)], 0))].into_iter().collect());
        let old = registry(0, &base);
        let mut new = registry(0, &base);
        new.set_module_code_units(IrModuleId(0), Arc::new([(CodeUnitId(0), function(0, &[], 0))].into_iter().collect()));

        let replaced = old.replaced_by(&new, &requires());
        let mut replaced: Vec<_> = replaced.iter_unordered().map(|(m, f)| (m.0, f.0)).collect();
        replaced.sort();
        assert_eq!(replaced, vec![(0, 1), (2, 0)]);
    }

    /// A call to a module its module does not require is a bug in the
    /// compiler, which `replaced_by` would miss the caller of.
    #[test]
    #[cfg(debug_assertions)]
    #[should_panic(expected = "which the module does not require")]
    fn a_call_outside_the_requires_is_caught() {
        let base: Arc<ModuleCodeUnits> = Arc::new([(CodeUnitId(0), function(0, &[module_ref(0, 1)], 0))].into_iter().collect());
        let old = registry(0, &base);
        let mut new = registry(0, &base);
        new.set_module_code_units(IrModuleId(3), Arc::new([(CodeUnitId(0), function(0, &[module_ref(1, 0)], 0))].into_iter().collect()));
        old.replaced_by(&new, &requires());
    }
}

