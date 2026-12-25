//! The built-in operation-preset catalogue (D-17): Cut, Engrave, Score, Guide.
//! Presets carry `OperationKind`s and default settings; the hammer turns one
//! into a first-class `Document.operations` entry through `OperationCreate`.
//!
//! Also the profile library (OP-03) and its tool/strategy definitions (OUT-07):
//! a profile is a definition (a `(process, strategy)` pair) plus settings and a
//! colour, and the definition registry holds each pair once.

use std::ops::{Deref, DerefMut};

use craft_behavior::IconId;
use eframe::egui;
use serde::{Deserialize, Serialize, Serializer};
use stencilcraft_doc::{OperationKind, Process, Strategy};

/// One built-in operation preset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OperationPreset {
    Cut,
    Engrave,
    Score,
    Guide,
}

impl OperationPreset {
    /// Every built-in preset, in catalogue order.
    pub const ALL: [Self; 4] = [Self::Cut, Self::Engrave, Self::Score, Self::Guide];

    pub fn label(self) -> &'static str {
        match self {
            Self::Cut => "Cut",
            Self::Engrave => "Engrave",
            Self::Score => "Score",
            Self::Guide => "Guide",
        }
    }

    pub fn icon(self) -> IconId {
        IconId::new(self.icon_name())
    }

    /// The first-class operation kind a new operation gets from this preset.
    pub fn kind(self) -> OperationKind {
        match self {
            Self::Cut => OperationKind::Cut,
            Self::Engrave => OperationKind::Engrave,
            Self::Score => OperationKind::Score,
            Self::Guide => OperationKind::Guide,
        }
    }

    /// The icon name stored on the created operation (`Operation.icon`).
    pub fn icon_name(self) -> &'static str {
        match self {
            Self::Cut => "scissors",
            Self::Engrave => "flame",
            Self::Score => "spline",
            Self::Guide => "ruler",
        }
    }
}

/// The default display name for a kind: the preset label where the kind matches
/// a preset, the kind's kebab-case wire name otherwise.
pub fn default_operation_name(kind: OperationKind) -> String {
    OperationPreset::ALL
        .iter()
        .copied()
        .find(|preset| preset.kind() == kind)
        .map(|preset| preset.label().to_string())
        .unwrap_or_else(|| kind.kind_name().to_string())
}

/// The name a new operation is born with: "Operation N", with N the first number from the
/// operation count plus one upward that no existing operation already uses. The app picks no
/// name that describes the work; renaming is the user's call.
pub fn next_operation_name<'a>(existing: impl IntoIterator<Item = &'a str>) -> String {
    let taken: Vec<&str> = existing.into_iter().map(str::trim).collect();
    let mut n = taken.len() + 1;
    loop {
        let name = format!("Operation {n}");
        if !taken.iter().any(|t| t.eq_ignore_ascii_case(&name)) {
            return name;
        }
        n += 1;
    }
}

/// Whether `name` is still the kind's default name: the preset label or the
/// wire name, compared case-insensitively after trimming. A custom name is not.
pub fn is_default_operation_name(name: &str, kind: OperationKind) -> bool {
    let name = name.trim();
    name.eq_ignore_ascii_case(&default_operation_name(kind))
        || name.eq_ignore_ascii_case(kind.kind_name())
}

/// Every operation kind that has a physical process; `Guide` is canvas-only and
/// has no `(process, strategy)` pair.
const NON_GUIDE_KINDS: [OperationKind; 9] = [
    OperationKind::Cut,
    OperationKind::KissCut,
    OperationKind::DieCut,
    OperationKind::Draw,
    OperationKind::Score,
    OperationKind::Engrave,
    OperationKind::Perforate,
    OperationKind::PrintThenCut,
    OperationKind::Punch,
];

/// The `(process, strategy)` pair a kind runs on; `None` for `Guide`.
pub fn pair_for_kind(kind: OperationKind) -> Option<(Process, Strategy)> {
    kind.process().map(|process| (process, kind.strategy()))
}

/// The `(process, strategy)` pair an operation's stored settings name: its
/// explicit strategy override, else the kind's default. `None` when the override
/// does not belong to the kind (e.g. a Cut stored with Raster).
pub fn pair_for_settings(
    kind: OperationKind,
    settings: &stencilcraft_doc::OperationSettings,
) -> Option<(Process, Strategy)> {
    let process = kind.process()?;
    let strategy = settings.strategy.unwrap_or_else(|| kind.strategy());
    (kind_for(process, strategy) == Some(kind)).then_some((process, strategy))
}

/// The kind a `(process, strategy)` pair names. The nine non-Guide kinds map
/// one-to-one, so the answer is unique.
pub fn kind_for(process: Process, strategy: Strategy) -> Option<OperationKind> {
    if process == Process::Laser && strategy == Strategy::Raster {
        return Some(OperationKind::Engrave);
    }
    NON_GUIDE_KINDS
        .into_iter()
        .find(|kind| kind.process() == Some(process) && kind.strategy() == strategy)
}

/// A reusable tool+strategy definition (OUT-07). The registry holds each
/// `(process, strategy)` pair once, so profiles share it by id.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Definition {
    /// Never 0, never `u64::MAX`, unique within the registry.
    pub id: u64,
    pub process: Process,
    pub strategy: Strategy,
}

/// The default for the `profile_limit` preference: how many profiles the library takes in.
///
/// The limit guards the entry points, where input is untrusted or unbounded: importing a
/// file over it is refused whole, and extracting or creating stops when the library is at it.
/// It never touches what is already saved: loading and saving keep every entry, and a library
/// already above the limit (a hand-edited settings file, an older version) only gets a warning.
pub const DEFAULT_PROFILE_LIMIT: usize = 1000;

/// The warning shown when `count` profiles are above the user's `limit`, or
/// `None` while the library is within it.
pub fn profile_limit_warning(count: usize, limit: usize) -> Option<String> {
    (count > limit).then(|| {
        crate::i18n::fill(
            "the profile library holds {count} profiles, above the profile limit of {limit} (profile_limit in the settings file)",
            &[("count", &count.to_string()), ("limit", &limit.to_string())],
        )
    })
}

/// A `Vec<T>` that keeps the entries it can read and holds every entry it could
/// not read aside, so one hostile profile or definition never costs the others.
/// `Deref`/`DerefMut` expose the readable items as a `Vec<T>`.
#[derive(Clone, Debug, PartialEq)]
pub struct Lenient<T> {
    items: Vec<T>,
    /// Values that failed to deserialize as `T`, stored structurally as the
    /// store's JSON value and written back beside the readable items.
    unreadable: Vec<serde_json::Value>,
    /// The saved field was not an array, so its one value sits in `unreadable`. While nothing
    /// else is added it is written back as it was read, not as a one-element array.
    was_not_an_array: bool,
}

impl<T> Default for Lenient<T> {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            unreadable: Vec::new(),
            was_not_an_array: false,
        }
    }
}

impl<T> Deref for Lenient<T> {
    type Target = Vec<T>;

    fn deref(&self) -> &Self::Target {
        &self.items
    }
}

impl<T> DerefMut for Lenient<T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.items
    }
}

impl<T> Lenient<T> {
    /// How many unreadable entries are held aside.
    pub fn unreadable_len(&self) -> usize {
        self.unreadable.len()
    }
}

/// One element of a saved list: a value that reads as `T`, else its raw value.
#[derive(Deserialize)]
#[serde(untagged)]
enum LenientEntry<T> {
    Known(T),
    Raw(serde_json::Value),
}

/// A saved list field: an array of entries, or one whole value kept aside.
#[derive(Deserialize)]
#[serde(untagged)]
enum LenientRepr<T> {
    Many(Vec<LenientEntry<T>>),
    One(serde_json::Value),
}

impl<'de, T> Deserialize<'de> for Lenient<T>
where
    T: Deserialize<'de>,
{
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let mut out = Lenient::default();
        match LenientRepr::<T>::deserialize(deserializer)? {
            LenientRepr::Many(entries) => {
                for entry in entries {
                    match entry {
                        LenientEntry::Known(item) => out.items.push(item),
                        LenientEntry::Raw(raw) => out.unreadable.push(raw),
                    }
                }
            }
            // The field is not an array: keep the whole value aside intact.
            LenientRepr::One(raw) => {
                out.unreadable.push(raw);
                out.was_not_an_array = true;
            }
        }
        Ok(out)
    }
}

impl<T: Serialize> Serialize for Lenient<T> {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        use serde::ser::SerializeSeq;

        if let [raw] = self.unreadable.as_slice()
            && self.was_not_an_array
            && self.items.is_empty()
        {
            return raw.serialize(serializer);
        }
        let mut seq = serializer.serialize_seq(Some(self.items.len() + self.unreadable.len()))?;
        for item in &self.items {
            seq.serialize_element(item)?;
        }
        for raw in &self.unreadable {
            seq.serialize_element(raw)?;
        }
        seq.end()
    }
}

/// True when a definition id is out of range or appears twice.
fn definitions_need_rekey(definitions: &[Definition]) -> bool {
    let mut seen = std::collections::BTreeSet::new();
    definitions
        .iter()
        .any(|d| d.id == 0 || d.id > MAX_PROFILE_ID || !seen.insert(d.id))
}

/// Re-keys every definition from 1 in file order and remaps profile references,
/// returning how many profile references changed.
fn rekey_definitions(definitions: &mut [Definition], profiles: &mut [Profile]) -> usize {
    let mut remap = std::collections::BTreeMap::new();
    for (index, definition) in definitions.iter_mut().enumerate() {
        let new_id = (index as u64).saturating_add(1);
        remap.entry(definition.id).or_insert(new_id);
        definition.id = new_id;
    }
    let mut changed = 0;
    for profile in profiles.iter_mut() {
        if let Some(new_id) = remap.get(&profile.definition)
            && profile.definition != *new_id
        {
            profile.definition = *new_id;
            changed += 1;
        }
    }
    changed
}

/// Finds the definition for `(process, strategy)` and, when absent, adds one
/// with `max(id) + 1`. Re-keys the registry first when an id is invalid or the
/// id space is used up, remapping profile references in the same step.
fn ensure_definition_inner(
    definitions: &mut Lenient<Definition>,
    profiles: &mut Lenient<Profile>,
    process: Process,
    strategy: Strategy,
) -> (u64, bool) {
    if let Some(existing) = definitions
        .iter()
        .find(|d| d.process == process && d.strategy == strategy)
    {
        return (existing.id, false);
    }
    let next = definitions
        .iter()
        .map(|d| d.id)
        .max()
        .and_then(|max| max.checked_add(1))
        .filter(|id| *id != 0 && *id <= MAX_PROFILE_ID);
    let id = match next {
        Some(id) if !definitions_need_rekey(&definitions.items) => id,
        _ => {
            rekey_definitions(&mut definitions.items, &mut profiles.items);
            (definitions.items.len() as u64).saturating_add(1)
        }
    };
    definitions.items.push(Definition {
        id,
        process,
        strategy,
    });
    (id, true)
}

/// Finds or creates the definition for a pair, returning its id.
pub fn ensure_definition(
    definitions: &mut Lenient<Definition>,
    profiles: &mut Lenient<Profile>,
    process: Process,
    strategy: Strategy,
) -> u64 {
    ensure_definition_inner(definitions, profiles, process, strategy).0
}

/// A source for a new profile (OUT-07): an existing definition, or a
/// `(process, strategy)` pair whose definition is reused or created once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DefinitionChoice {
    Existing(u64),
    Pair(Process, Strategy),
}

/// Why [`new_profile_from_definition`] refused to create a profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NewProfileError {
    /// No definition carries the chosen id (T-3-24).
    UnknownDefinition,
    /// The chosen pair has no physical kind, such as Guide.
    UnsupportedPair,
    /// The library is at its profile limit.
    TooManyProfiles,
    /// The profile id space is used up.
    IdsExhausted,
}

impl std::fmt::Display for NewProfileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let text = match self {
            Self::UnknownDefinition => "unknown definition",
            Self::UnsupportedPair => "that tool and strategy have no operation",
            Self::TooManyProfiles => "the profile library is at its limit",
            Self::IdsExhausted => "no profile id is left",
        };
        f.write_str(text)
    }
}

/// The known process labels, matched by value so a new craft-libs variant falls
/// back to its lower-case debug name instead of failing to compile or panicking.
const PROCESS_LABELS: &[(Process, &str)] = &[
    (Process::Laser, "Laser"),
    (Process::Mill, "Mill"),
    (Process::Knife, "Knife"),
    (Process::Pen, "Pen"),
    (Process::Creaser, "Creaser"),
    (Process::Punch, "Punch"),
    (Process::Print, "Print"),
];

/// The known strategy labels, matched by value for the same fallback rule.
const STRATEGY_LABELS: &[(Strategy, &str)] = &[
    (Strategy::Line, "Line"),
    (Strategy::Fill, "Fill"),
    (Strategy::Raster, "Raster"),
    (Strategy::Pocket, "Pocket"),
    (Strategy::Drill, "Drill"),
    (Strategy::Score, "Score"),
    (Strategy::KissCut, "Kiss cut"),
    (Strategy::DieCut, "Die cut"),
    (Strategy::Perforate, "Perforate"),
    (Strategy::Guide, "Guide"),
];

/// The English name of a process.
pub fn process_label(process: Process) -> String {
    PROCESS_LABELS
        .iter()
        .find(|(known, _)| *known == process)
        .map(|(_, label)| (*label).to_string())
        .unwrap_or_else(|| format!("{process:?}").to_lowercase())
}

/// The English name of a strategy.
pub fn strategy_label(strategy: Strategy) -> String {
    STRATEGY_LABELS
        .iter()
        .find(|(known, _)| *known == strategy)
        .map(|(_, label)| (*label).to_string())
        .unwrap_or_else(|| format!("{strategy:?}").to_lowercase())
}

/// A tool and strategy pair as one row label, such as `Laser · Fill`.
pub fn pair_label(process: Process, strategy: Strategy) -> String {
    format!("{} · {}", process_label(process), strategy_label(strategy))
}

/// The English display name of an operation kind.
pub fn kind_label(kind: OperationKind) -> String {
    match kind {
        OperationKind::Cut => "Cut".to_string(),
        OperationKind::KissCut => "Kiss cut".to_string(),
        OperationKind::DieCut => "Die cut".to_string(),
        OperationKind::Draw => "Draw".to_string(),
        OperationKind::Score => "Score".to_string(),
        OperationKind::Engrave => "Engrave".to_string(),
        OperationKind::Perforate => "Perforate".to_string(),
        OperationKind::PrintThenCut => "Print then cut".to_string(),
        OperationKind::Punch => "Punch".to_string(),
        OperationKind::Guide => "Guide".to_string(),
    }
}

/// The tool an operation runs on, as the Operations row and the preview legend
/// show it: `Laser (Line)` for laser kinds, the kind label alone (`Score`) for
/// kinds without a G-code driver.
pub fn emission_label(kind: OperationKind) -> String {
    match kind.process() {
        Some(Process::Laser) if stencilcraft_gcode::support(kind).is_ok() => {
            format!("Laser ({})", strategy_label(kind.strategy()))
        }
        _ => kind_label(kind),
    }
}

/// The tool and strategy a profile runs, even while its definition id is unresolved.
pub fn profile_pair_label(profile: &Profile) -> String {
    match profile.kind.process() {
        Some(process) => pair_label(
            process,
            profile
                .settings
                .strategy
                .unwrap_or_else(|| profile.kind.strategy()),
        ),
        None => kind_label(profile.kind),
    }
}

/// The row label of a definition.
pub fn definition_label(definition: &Definition) -> String {
    pair_label(definition.process, definition.strategy)
}

/// One pair the New profile picker can offer (OUT-07). `defined` distinguishes
/// reusing a definition ("In use") from creating one for a new pair ("Other").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SelectablePair {
    pub process: Process,
    pub strategy: Strategy,
    pub kind: OperationKind,
    pub defined: bool,
}

/// Declaration order of the process axis, so the picker is stable.
const PROCESS_ORDER: [Process; 7] = [
    Process::Laser,
    Process::Mill,
    Process::Knife,
    Process::Pen,
    Process::Creaser,
    Process::Punch,
    Process::Print,
];

/// Declaration order of the strategy axis, so the picker is stable.
const STRATEGY_ORDER: [Strategy; 10] = [
    Strategy::Line,
    Strategy::Fill,
    Strategy::Raster,
    Strategy::Pocket,
    Strategy::Drill,
    Strategy::Score,
    Strategy::KissCut,
    Strategy::DieCut,
    Strategy::Perforate,
    Strategy::Guide,
];

/// Every pair with a kind, in process-then-strategy declaration order, flagged
/// when the registry already holds its definition. Pairs without a kind
/// (Guide) are not offered.
pub fn selectable_pairs(definitions: &[Definition]) -> Vec<SelectablePair> {
    let mut pairs = Vec::new();
    for process in PROCESS_ORDER {
        for strategy in STRATEGY_ORDER {
            let Some(kind) = kind_for(process, strategy) else {
                continue;
            };
            pairs.push(SelectablePair {
                process,
                strategy,
                kind,
                defined: definitions
                    .iter()
                    .any(|d| d.process == process && d.strategy == strategy),
            });
        }
    }
    pairs
}

/// The colour a new profile of `kind` starts with: the base profile's, else the
/// muted default.
pub fn default_profile_color(kind: OperationKind) -> &'static str {
    BASE_PROFILES
        .iter()
        .find(|(_, base, _, _)| *base == kind)
        .map(|(_, _, _, color)| *color)
        .unwrap_or("#9aa0a6")
}

/// Create a profile from an existing definition or an explicitly chosen pair
/// (OUT-07). An existing definition is reused untouched; a pair creates at most
/// one definition. Returns the new profile's index. Unknown input and a full
/// library change nothing.
pub fn new_profile_from_definition(
    definitions: &mut Lenient<Definition>,
    profiles: &mut Lenient<Profile>,
    choice: DefinitionChoice,
    color: impl Into<String>,
    limit: usize,
) -> Result<usize, NewProfileError> {
    let (process, strategy) = match choice {
        DefinitionChoice::Existing(id) => {
            let Some(definition) = definitions.iter().find(|d| d.id == id) else {
                return Err(NewProfileError::UnknownDefinition);
            };
            (definition.process, definition.strategy)
        }
        DefinitionChoice::Pair(process, strategy) => (process, strategy),
    };
    let Some(kind) = kind_for(process, strategy) else {
        return Err(NewProfileError::UnsupportedPair);
    };
    if profiles.len() >= limit {
        return Err(NewProfileError::TooManyProfiles);
    }
    let Some(id) = next_profile_id(&profiles.items) else {
        return Err(NewProfileError::IdsExhausted);
    };
    let raster = strategy == Strategy::Raster;
    let definition = match choice {
        DefinitionChoice::Existing(id) => id,
        DefinitionChoice::Pair(process, strategy) => {
            ensure_definition(definitions, profiles, process, strategy)
        }
    };
    let mut settings = stencilcraft_doc::OperationSettings::default();
    if raster {
        settings.strategy = Some(Strategy::Raster);
        settings.raster = Some(Default::default());
    }
    let name = unique_profile_name(&profiles.items, &pair_label(process, strategy));
    let index = profiles.items.len();
    profiles.items.push(Profile {
        id,
        definition,
        name,
        kind,
        settings,
        color: color.into(),
    });
    Ok(index)
}

/// A name for a new profile: the operation's own name, or `Name N` when it is
/// taken. Bounded by the number of profiles, so it always terminates.
fn unique_profile_name(profiles: &[Profile], desired: &str) -> String {
    if !profiles.iter().any(|p| p.name == desired) {
        return desired.to_owned();
    }
    for n in 2..=profiles.len().saturating_add(2) {
        let candidate = format!("{desired} {n}");
        if !profiles.iter().any(|p| p.name == candidate) {
            return candidate;
        }
    }
    format!("{desired} {}", profiles.len().saturating_add(2))
}

/// Whether every number in these settings is finite (T-3-08): a non-finite one
/// cannot be compared reliably after serialization, so extraction skips it.
fn settings_are_finite(settings: &stencilcraft_doc::OperationSettings) -> bool {
    settings.power.is_finite()
        && settings.speed_mm_per_min.is_finite()
        && settings.focus_mm.is_finite()
        && settings.kerf_mm.is_finite()
        && settings.punch_diameter_mm.is_none_or(f64::is_finite)
        && settings
            .tabs
            .iter()
            .all(|tab| tab.offset_mm.is_finite() && tab.width_mm.is_finite())
}

/// A reusable operation preset: a kind plus its settings, stored in the app
/// preferences so it works in every document (OP-03).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    /// Stable identity for the library (dedupe, import and future links).
    #[serde(default)]
    pub id: u64,
    /// The definition this profile uses (OUT-07); 0 means "not migrated yet".
    #[serde(default)]
    pub definition: u64,
    pub name: String,
    pub kind: OperationKind,
    pub settings: stencilcraft_doc::OperationSettings,
    /// `#rrggbb`; linked operations show it as their swatch colour.
    #[serde(default)]
    pub color: String,
}

impl Profile {
    pub fn new(
        id: u64,
        definition: u64,
        name: impl Into<String>,
        kind: OperationKind,
        color: impl Into<String>,
    ) -> Self {
        Self {
            id,
            definition,
            name: name.into(),
            kind,
            settings: stencilcraft_doc::OperationSettings::default(),
            color: color.into(),
        }
    }

    /// The parameter summary shown under the profile name.
    pub fn summary(&self) -> String {
        let s = &self.settings;
        // Focus shows only when a profile stores one: no catalog machine applies it yet.
        let focus = if s.focus_mm == 0.0 {
            String::new()
        } else {
            format!(" · focus {}", s.focus_mm)
        };
        format!(
            "{}% · {} mm/min · {}×{focus} · kerf {}",
            s.power, s.speed_mm_per_min, s.passes, s.kerf_mm
        )
    }
}

/// The built-in operation profiles (OP-03): a base kind and the settings a
/// freshly created operation of that kind carries. `Guide` is canvas-only and
/// has no profile.
pub const BASE_PROFILES: [(u64, OperationKind, &str, &str); 3] = [
    (1, OperationKind::Cut, "Cut", "#e5484d"),
    (2, OperationKind::Score, "Score", "#f5a524"),
    (3, OperationKind::Engrave, "Engrave", "#30a46c"),
];

/// The identity of a profile's kind+settings, used to dedupe imports and to
/// derive operation links. `f64` rules out `Hash`, so serialize instead.
pub fn profile_key(kind: OperationKind, settings: &stencilcraft_doc::OperationSettings) -> String {
    serde_json::to_string(&(kind, settings)).unwrap_or_default()
}

/// The largest profile id: profiles are stored in TOML, whose integers are signed 64-bit.
pub(crate) const MAX_PROFILE_ID: u64 = i64::MAX as u64;

/// The next free profile id after the highest in `profiles`. When the highest id has reached
/// the storable limit (or `u64::MAX`), the lowest unused id is handed out instead. `None` only
/// when every id is taken. Id 0 is reserved and never handed out.
pub fn next_profile_id(profiles: &[Profile]) -> Option<u64> {
    let next = profiles
        .iter()
        .map(|p| p.id)
        .max()
        .unwrap_or(0)
        .checked_add(1);
    if let Some(next) = next.filter(|next| *next <= MAX_PROFILE_ID) {
        return Some(next);
    }
    let used: std::collections::BTreeSet<u64> = profiles.iter().map(|p| p.id).collect();
    (1..=profiles.len() as u64 + 1).find(|id| !used.contains(id))
}

/// Hands out profile ids for a batch, such as an import, in constant time each: `next_profile_id`
/// scans the whole library, which is quadratic when called once per imported profile.
pub struct IdPool {
    used: std::collections::HashSet<u64>,
    next: u64,
    fallback: u64,
}

impl IdPool {
    pub fn new(profiles: &[Profile]) -> Self {
        let used: std::collections::HashSet<u64> = profiles.iter().map(|p| p.id).collect();
        let next = used.iter().copied().max().unwrap_or(0).saturating_add(1);
        Self {
            used,
            next,
            fallback: 1,
        }
    }

    /// Whether `id` is already in the library or was handed out.
    pub fn is_taken(&self, id: u64) -> bool {
        self.used.contains(&id)
    }

    /// Marks an id the caller keeps as used.
    pub fn take(&mut self, id: u64) {
        self.used.insert(id);
    }

    /// The next free id: above the highest while that is storable, else the lowest unused one.
    /// `None` only when every id is taken. Id 0 is reserved and never handed out.
    pub fn allocate(&mut self) -> Option<u64> {
        while self.next <= MAX_PROFILE_ID {
            let id = self.next;
            self.next += 1;
            if self.used.insert(id) {
                return Some(id);
            }
        }
        while self.fallback <= MAX_PROFILE_ID {
            let id = self.fallback;
            self.fallback += 1;
            if self.used.insert(id) {
                return Some(id);
            }
        }
        None
    }
}

/// What [`extract_profiles`] did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Extraction {
    /// Profiles added to the library.
    pub added: usize,
    /// Operations that reused a definition already in the registry.
    pub reused_definitions: usize,
    /// Definitions created for a new tool+strategy pair.
    pub created_definitions: usize,
    /// Operations skipped because their settings held a non-finite number.
    pub skipped_non_finite: usize,
    /// Operations left out because the library already held the saved-profile cap.
    /// Extraction stopped early because no profile id was left to hand out.
    pub ids_exhausted: bool,
    /// Extraction stopped early because the library is at its profile limit.
    pub library_full: bool,
}

/// Extract a profile from every operation whose definition+settings are not
/// already in the library. Repeated extraction adds nothing (OUT-07): the
/// definition is reused by `(process, strategy)` and the profile by
/// `(definition, settings)`, including profiles added earlier in this call.
pub fn extract_profiles(
    profiles: &mut Lenient<Profile>,
    definitions: &mut Lenient<Definition>,
    ops: &[stencilcraft_doc::Operation],
    limit: usize,
) -> Extraction {
    let mut report = Extraction::default();
    for op in ops {
        let Some(process) = op.kind.process() else {
            continue;
        };
        let strategy = op.effective_strategy();
        if !settings_are_finite(&op.settings) {
            report.skipped_non_finite += 1;
            continue;
        }
        let existing = definitions
            .iter()
            .find(|d| d.process == process && d.strategy == strategy)
            .map(|d| d.id);
        if let Some(definition) = existing {
            if profiles
                .iter()
                .any(|p| p.definition == definition && p.settings == op.settings)
            {
                continue;
            }
            if profiles.items.len() >= limit {
                report.library_full = true;
                return report;
            }
            let Some(id) = next_profile_id(&profiles.items) else {
                report.ids_exhausted = true;
                return report;
            };
            let name = unique_profile_name(&profiles.items, &op.name);
            profiles.items.push(Profile {
                id,
                definition,
                name,
                kind: op.kind,
                settings: op.settings.clone(),
                color: op.color.clone().unwrap_or_else(|| "#9aa0a6".to_string()),
            });
            report.added += 1;
            report.reused_definitions += 1;
        } else {
            if profiles.items.len() >= limit {
                report.library_full = true;
                return report;
            }
            let Some(id) = next_profile_id(&profiles.items) else {
                report.ids_exhausted = true;
                return report;
            };
            let definition = ensure_definition(definitions, profiles, process, strategy);
            let name = unique_profile_name(&profiles.items, &op.name);
            profiles.items.push(Profile {
                id,
                definition,
                name,
                kind: op.kind,
                settings: op.settings.clone(),
                color: op.color.clone().unwrap_or_else(|| "#9aa0a6".to_string()),
            });
            report.added += 1;
            report.created_definitions += 1;
        }
    }
    report
}

/// What [`migrate_profiles`] did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Migration {
    /// Legacy profiles that gained a definition.
    pub migrated: usize,
    /// Profiles whose definition was dangling or named another kind.
    pub repaired: usize,
    /// Profiles already pointing at their kind's definition.
    pub already_current: usize,
    /// Guide (or otherwise unpaired) profiles, left as they were.
    pub unmigrated: usize,
    /// Definitions created while migrating.
    pub created_definitions: usize,
    /// Definitions re-keyed because an id was invalid or duplicated.
    pub rekeyed: usize,
    /// Duplicate `(process, strategy)` definitions collapsed.
    pub collapsed_definitions: usize,
    /// Profiles remapped from a collapsed duplicate definition.
    pub remapped: usize,
}

impl Migration {
    /// Whether anything in the file needed changing.
    pub fn changed(&self) -> bool {
        self.migrated > 0
            || self.repaired > 0
            || self.created_definitions > 0
            || self.rekeyed > 0
            || self.collapsed_definitions > 0
            || self.remapped > 0
    }
}

/// Collapses duplicate `(process, strategy)` definitions to the first entry,
/// remapping profiles that pointed at a later one.
fn collapse_duplicate_definitions(
    definitions: &mut Lenient<Definition>,
    profiles: &mut Lenient<Profile>,
    report: &mut Migration,
) {
    let mut seen: Vec<(Process, Strategy, u64)> = Vec::new();
    let mut remap = std::collections::BTreeMap::new();
    let mut kept = Vec::new();
    for definition in definitions.items.drain(..) {
        if let Some((_, _, first)) = seen.iter().find(|(process, strategy, _)| {
            *process == definition.process && *strategy == definition.strategy
        }) {
            if definition.id != *first {
                remap.insert(definition.id, *first);
                report.collapsed_definitions += 1;
            }
        } else {
            seen.push((definition.process, definition.strategy, definition.id));
            kept.push(definition);
        }
    }
    definitions.items = kept;
    for profile in profiles.items.iter_mut() {
        if let Some(first) = remap.get(&profile.definition) {
            profile.definition = *first;
            report.remapped += 1;
        }
    }
}

/// Brings saved profiles up to the definition model without losing any: it
/// assigns a definition to legacy profiles, repairs dangling or mismatched
/// references from the stored kind, and collapses duplicate definition pairs.
/// It never removes, merges or reorders a profile, and a second run changes
/// nothing.
pub fn migrate_profiles(
    definitions: &mut Lenient<Definition>,
    profiles: &mut Lenient<Profile>,
) -> Migration {
    let mut report = Migration::default();
    if definitions_need_rekey(&definitions.items) {
        report.remapped += rekey_definitions(&mut definitions.items, &mut profiles.items);
        report.rekeyed = definitions.len();
    }
    collapse_duplicate_definitions(definitions, profiles, &mut report);
    for index in 0..profiles.items.len() {
        let Some((kind, definition)) = profiles.items.get(index).map(|p| (p.kind, p.definition))
        else {
            continue;
        };
        let Some(process) = kind.process() else {
            report.unmigrated += 1;
            continue;
        };
        let strategy = profiles.items[index]
            .settings
            .strategy
            .unwrap_or_else(|| kind.strategy());
        let current = definition != 0
            && definitions
                .iter()
                .any(|d| d.id == definition && d.process == process && d.strategy == strategy);
        if current {
            report.already_current += 1;
            continue;
        }
        let (new_id, created) = ensure_definition_inner(definitions, profiles, process, strategy);
        if let Some(profile) = profiles.items.get_mut(index) {
            profile.definition = new_id;
        }
        if created {
            report.created_definitions += 1;
        }
        if definition == 0 {
            report.migrated += 1;
        } else {
            report.repaired += 1;
        }
    }
    report
}

/// The profile an operation is linked to, if any: same kind and settings and
/// not explicitly unlinked this session. Editing the settings unlinks it.
pub fn operation_profile<'a>(
    op: &stencilcraft_doc::Operation,
    profiles: &'a [Profile],
    detached: &std::collections::BTreeSet<u64>,
) -> Option<&'a str> {
    linked_profile(op, profiles, detached).map(|p| p.name.as_str())
}

/// The profile an operation is linked to, for its swatch colour.
pub fn matching_profile<'a>(
    op: &stencilcraft_doc::Operation,
    profiles: &'a [Profile],
) -> Option<&'a Profile> {
    profiles
        .iter()
        .find(|p| p.kind == op.kind && p.settings == op.settings)
}

fn linked_profile<'a>(
    op: &stencilcraft_doc::Operation,
    profiles: &'a [Profile],
    detached: &std::collections::BTreeSet<u64>,
) -> Option<&'a Profile> {
    if detached.contains(&op.id) {
        return None;
    }
    matching_profile(op, profiles)
}

/// The operations currently linked to `profile`, in document order.
pub fn linked_operation_ids(
    profile: &Profile,
    ops: &[stencilcraft_doc::Operation],
    detached: &std::collections::BTreeSet<u64>,
) -> Vec<u64> {
    ops.iter()
        .filter(|op| {
            !detached.contains(&op.id) && op.kind == profile.kind && op.settings == profile.settings
        })
        .map(|op| op.id)
        .collect()
}

/// How many operations in the document are linked to `profile` right now.
pub fn linked_count(
    profile: &Profile,
    ops: &[stencilcraft_doc::Operation],
    detached: &std::collections::BTreeSet<u64>,
) -> usize {
    ops.iter()
        .filter(|op| {
            !detached.contains(&op.id) && op.kind == profile.kind && op.settings == profile.settings
        })
        .count()
}

/// Whether applying `profile` would change this operation's kind or settings.
pub fn profile_differs(op: &stencilcraft_doc::Operation, profile: &Profile) -> bool {
    op.kind != profile.kind || op.settings != profile.settings
}

/// The profile an operation's link toggle takes it to: a profile whose kind and
/// settings it already runs, else one on the same kind and strategy, else any
/// profile of its kind. `None` when no profile runs that kind at all.
pub fn link_candidate<'a>(
    op: &stencilcraft_doc::Operation,
    profiles: &'a [Profile],
) -> Option<&'a Profile> {
    let of_kind = || {
        profiles
            .iter()
            .filter(move |profile| profile.kind == op.kind)
    };
    of_kind()
        .find(|profile| !profile_differs(op, profile))
        .or_else(|| {
            of_kind().find(|profile| effective_strategy_of(profile) == op.effective_strategy())
        })
        .or_else(|| of_kind().next())
}

/// The strategy a profile's settings ask for.
fn effective_strategy_of(profile: &Profile) -> stencilcraft_doc::Strategy {
    profile
        .settings
        .strategy
        .unwrap_or_else(|| profile.kind.strategy())
}

/// `#rrggbb` → egui colour; unparseable text falls back to the muted ink.
pub fn profile_color(profile: &Profile) -> egui::Color32 {
    stencilcraft_ui_egui::parse_hex_colour(&profile.color)
        .unwrap_or(stencilcraft_ui_egui::GUIDE_LAYER_INK)
}

#[cfg(test)]
mod tests {
    use super::*;
    use stencilcraft_doc::{Operation, OperationSettings};

    fn definition(id: u64, process: Process, strategy: Strategy) -> Definition {
        Definition {
            id,
            process,
            strategy,
        }
    }

    fn profile(id: u64, name: &str, kind: OperationKind) -> Profile {
        Profile::new(id, 0, name, kind, "#000000")
    }

    fn operation(id: u64, name: &str, kind: OperationKind, power: f64) -> Operation {
        let settings = OperationSettings {
            power,
            ..Default::default()
        };
        Operation {
            id,
            name: name.to_string(),
            kind,
            settings,
            color: None,
            visible: true,
            locked: false,
            members: Vec::new(),
            icon: None,
        }
    }

    #[test]
    fn link_candidate_prefers_the_same_kind_and_strategy_then_any_of_the_kind() {
        let mut exact = profile(1, "Engrave", OperationKind::Engrave);
        exact.settings.power = 40.0;
        let mut other_engrave = profile(2, "Score hint", OperationKind::Engrave);
        other_engrave.settings.power = 90.0;
        let mut raster = profile(3, "Laser · Raster", OperationKind::Engrave);
        raster.settings.strategy = Some(Strategy::Raster);
        let profiles = vec![exact.clone(), other_engrave.clone(), raster.clone()];

        // An operation that already runs a profile takes that one.
        let mut op = operation(10, "op", OperationKind::Engrave, 40.0);
        op.settings = exact.settings.clone();
        assert_eq!(
            link_candidate(&op, &profiles).map(|p| p.name.clone()),
            Some("Engrave".to_string())
        );

        // A Raster operation takes the Raster profile, not the first of its kind.
        let mut op = operation(11, "photo", OperationKind::Engrave, 80.0);
        op.settings.strategy = Some(Strategy::Raster);
        assert_eq!(
            link_candidate(&op, &profiles).map(|p| p.name.clone()),
            Some("Laser · Raster".to_string())
        );

        // With no profile of its strategy, any profile of its kind, and none for
        // a kind no profile runs.
        let line = vec![other_engrave.clone()];
        assert_eq!(
            link_candidate(&op, &line).map(|p| p.name.clone()),
            Some("Score hint".to_string())
        );
        let cut = operation(12, "cut", OperationKind::Cut, 100.0);
        assert!(link_candidate(&cut, &profiles).is_none());
    }

    #[test]
    fn catalogue_is_cut_engrave_score_guide_with_matching_kinds() {
        assert_eq!(
            OperationPreset::ALL,
            [
                OperationPreset::Cut,
                OperationPreset::Engrave,
                OperationPreset::Score,
                OperationPreset::Guide
            ]
        );
        assert_eq!(OperationPreset::Cut.kind(), OperationKind::Cut);
        assert_eq!(OperationPreset::Engrave.kind(), OperationKind::Engrave);
        assert_eq!(OperationPreset::Score.kind(), OperationKind::Score);
        assert_eq!(OperationPreset::Guide.kind(), OperationKind::Guide);
        for preset in OperationPreset::ALL {
            assert_eq!(
                preset.kind().is_guide(),
                preset == OperationPreset::Guide,
                "Guide is canvas-only"
            );
            assert!(!preset.label().is_empty());
            assert!(!preset.icon_name().is_empty());
        }
    }

    #[test]
    fn every_non_guide_kind_round_trips_through_its_pair() {
        for kind in NON_GUIDE_KINDS {
            let (process, strategy) = pair_for_kind(kind).expect("a physical kind has a pair");
            assert_eq!(kind_for(process, strategy), Some(kind));
        }
        assert_eq!(pair_for_kind(OperationKind::Guide), None);
    }

    #[test]
    fn ensure_definition_reuses_the_pair_and_increments_the_highest_id() {
        let mut definitions = Lenient::default();
        let mut profiles = Lenient::default();
        let first = ensure_definition(
            &mut definitions,
            &mut profiles,
            Process::Laser,
            Strategy::Line,
        );
        let again = ensure_definition(
            &mut definitions,
            &mut profiles,
            Process::Laser,
            Strategy::Line,
        );
        assert_eq!(first, again);
        assert_eq!(definitions.len(), 1);
        let second = ensure_definition(
            &mut definitions,
            &mut profiles,
            Process::Laser,
            Strategy::Fill,
        );
        assert_eq!(second, first.saturating_add(1));
        assert_eq!(definitions.len(), 2);
    }

    #[test]
    fn ensure_definition_rekeys_when_the_id_space_is_used_up() {
        let mut definitions = Lenient::default();
        definitions.push(definition(u64::MAX, Process::Laser, Strategy::Line));
        definitions.push(definition(5, Process::Laser, Strategy::Fill));
        let mut profiles = Lenient::default();
        let mut a = profile(1, "A", OperationKind::Cut);
        a.definition = u64::MAX;
        let mut b = profile(2, "B", OperationKind::Engrave);
        b.definition = 5;
        profiles.push(a);
        profiles.push(b);

        let id = ensure_definition(
            &mut definitions,
            &mut profiles,
            Process::Laser,
            Strategy::Perforate,
        );

        assert!(definitions.iter().all(|d| d.id != 0 && d.id != u64::MAX));
        let mut seen = std::collections::BTreeSet::new();
        for definition in definitions.iter() {
            assert!(seen.insert(definition.id), "ids are unique");
        }
        assert_eq!(profiles[0].definition, 1);
        assert_eq!(profiles[1].definition, 2);
        assert_eq!(id, 3);
    }

    #[test]
    fn ensure_definition_rekeys_before_an_id_leaves_the_storage_range() {
        let mut definitions = Lenient::default();
        definitions.push(definition(i64::MAX as u64, Process::Laser, Strategy::Line));
        let mut profiles = Lenient::default();
        let mut a = profile(1, "A", OperationKind::Cut);
        a.definition = i64::MAX as u64;
        profiles.push(a);

        let id = ensure_definition(
            &mut definitions,
            &mut profiles,
            Process::Laser,
            Strategy::Fill,
        );

        assert!(
            definitions
                .iter()
                .all(|d| d.id != 0 && d.id <= i64::MAX as u64)
        );
        assert!(id <= i64::MAX as u64);
        assert_eq!(profiles[0].definition, 1);
    }

    #[test]
    fn extraction_shares_one_definition_per_kind() {
        let mut definitions = Lenient::default();
        let mut profiles = Lenient::default();
        let ops = [
            operation(1, "Cut A", OperationKind::Cut, 10.0),
            operation(2, "Cut B", OperationKind::Cut, 20.0),
            operation(3, "Engrave", OperationKind::Engrave, 30.0),
        ];
        let report = extract_profiles(&mut profiles, &mut definitions, &ops, DEFAULT_PROFILE_LIMIT);
        assert_eq!(report.added, 3);
        assert_eq!(profiles.len(), 3);
        assert_eq!(definitions.len(), 2);
        assert_eq!(profiles[0].definition, profiles[1].definition);
        assert_ne!(profiles[0].definition, profiles[2].definition);
    }

    #[test]
    fn a_saved_field_that_is_not_an_array_is_written_back_as_it_was() {
        let doc = craft_settings::document::parse("definitions = \"kept\"\n").expect("valid TOML");
        let (mut probe, _errors) =
            craft_settings::document::deserialize_sections::<LenientProbe>(&doc);
        let written = serde_json::to_value(&probe.definitions).expect("serializes");
        assert_eq!(written, serde_json::json!("kept"));
        probe
            .definitions
            .push(definition(1, Process::Laser, Strategy::Line));
        let written = serde_json::to_value(&probe.definitions).expect("serializes");
        assert_eq!(
            written.as_array().map(Vec::len),
            Some(2),
            "once something is added the old value stays beside it"
        );
    }

    #[test]
    fn a_highest_id_of_u64_max_still_leaves_a_free_id() {
        let profiles = [profile(u64::MAX, "Top", OperationKind::Cut)];
        let id = next_profile_id(&profiles).expect("lower ids are free");
        assert!(id != 0 && id <= MAX_PROFILE_ID);
    }

    #[test]
    fn extraction_stops_at_the_profile_limit() {
        let mut definitions = Lenient::default();
        let mut profiles = Lenient::default();
        for id in 1..DEFAULT_PROFILE_LIMIT as u64 {
            profiles.push(profile(id, &format!("P{id}"), OperationKind::Cut));
        }
        let ops = [
            operation(1, "Fits", OperationKind::Cut, 10.0),
            operation(2, "Extra cut", OperationKind::Cut, 20.0),
            operation(3, "Extra engrave", OperationKind::Engrave, 30.0),
        ];
        let report = extract_profiles(&mut profiles, &mut definitions, &ops, DEFAULT_PROFILE_LIMIT);
        assert_eq!(report.added, 1);
        assert!(report.library_full);
        assert_eq!(profiles.len(), DEFAULT_PROFILE_LIMIT);
        assert_eq!(
            definitions.len(),
            1,
            "no definition is created for an operation that cannot be kept"
        );
    }

    #[test]
    fn a_new_profile_is_refused_at_the_limit_and_nothing_changes() {
        let mut definitions = Lenient::default();
        let mut profiles = Lenient::default();
        for id in 1..=3_u64 {
            profiles.push(profile(id, &format!("P{id}"), OperationKind::Cut));
        }
        let before = (definitions.clone(), profiles.clone());
        let result = new_profile_from_definition(
            &mut definitions,
            &mut profiles,
            DefinitionChoice::Pair(Process::Laser, Strategy::Fill),
            "#000000",
            3,
        );
        assert_eq!(result, Err(NewProfileError::TooManyProfiles));
        assert_eq!((definitions, profiles), before);
    }

    #[test]
    fn a_library_above_the_limit_is_refused_new_profiles_but_keeps_its_own() {
        let mut definitions = Lenient::default();
        let mut profiles = Lenient::default();
        for id in 1..=5_u64 {
            profiles.push(profile(id, &format!("P{id}"), OperationKind::Cut));
        }
        let result = new_profile_from_definition(
            &mut definitions,
            &mut profiles,
            DefinitionChoice::Pair(Process::Laser, Strategy::Fill),
            "#000000",
            2,
        );
        assert_eq!(result, Err(NewProfileError::TooManyProfiles));
        assert_eq!(profiles.len(), 5);
    }

    #[test]
    fn the_id_pool_never_repeats_an_id_and_skips_zero() {
        let profiles = [
            profile(1, "A", OperationKind::Cut),
            profile(MAX_PROFILE_ID, "B", OperationKind::Cut),
        ];
        let mut pool = IdPool::new(&profiles);
        let mut seen = std::collections::HashSet::from([1, MAX_PROFILE_ID]);
        for _ in 0..50 {
            let id = pool.allocate().expect("ids are free");
            assert!(id != 0 && seen.insert(id), "id {id} repeated or reserved");
        }
    }

    #[test]
    fn the_limit_warning_appears_only_above_the_limit() {
        assert_eq!(profile_limit_warning(1000, 1000), None);
        let warning = profile_limit_warning(1001, 1000).expect("above the limit");
        assert!(warning.contains("1001") && warning.contains("1000"));
    }

    #[test]
    fn the_next_profile_id_is_found_below_a_maxed_out_highest_id() {
        let profiles = [
            profile(i64::MAX as u64, "Max", OperationKind::Cut),
            profile(1, "One", OperationKind::Cut),
            profile(3, "Three", OperationKind::Cut),
        ];
        assert_eq!(next_profile_id(&profiles), Some(2));
        assert_eq!(next_profile_id(&profiles[1..]), Some(4));
    }

    #[test]
    fn extracting_twice_adds_nothing_and_leaves_the_registry_alone() {
        let mut definitions = Lenient::default();
        let mut profiles = Lenient::default();
        let ops = [
            operation(1, "Cut", OperationKind::Cut, 10.0),
            operation(2, "Engrave", OperationKind::Engrave, 20.0),
        ];
        let first = extract_profiles(&mut profiles, &mut definitions, &ops, DEFAULT_PROFILE_LIMIT);
        let profiles_before = profiles.clone();
        let definitions_before = definitions.clone();
        let second = extract_profiles(&mut profiles, &mut definitions, &ops, DEFAULT_PROFILE_LIMIT);
        assert_eq!(first.added, 2);
        assert_eq!(second.added, 0);
        assert_eq!(profiles, profiles_before);
        assert_eq!(definitions, definitions_before);
    }

    #[test]
    fn extraction_dedupes_equal_settings_and_skips_non_finite_ones() {
        let mut definitions = Lenient::default();
        let mut profiles = Lenient::default();
        let ops = [
            operation(1, "A", OperationKind::Cut, 10.0),
            operation(2, "B", OperationKind::Cut, 10.0),
            operation(3, "NaN", OperationKind::Cut, f64::NAN),
        ];
        let report = extract_profiles(&mut profiles, &mut definitions, &ops, DEFAULT_PROFILE_LIMIT);
        assert_eq!(report.added, 1);
        assert_eq!(report.skipped_non_finite, 1);
        assert_eq!(profiles.len(), 1);
    }

    #[test]
    fn extraction_stops_at_the_saved_profile_cap_and_reports_the_rest() {
        let mut definitions = Lenient::default();
        let mut profiles = Lenient::default();
        for n in 0..DEFAULT_PROFILE_LIMIT {
            profiles.push(profile(n as u64 + 1, &format!("P{n}"), OperationKind::Cut));
        }
        let ops = [
            operation(1, "New A", OperationKind::Engrave, 30.0),
            operation(2, "New B", OperationKind::Engrave, 31.0),
        ];
        let report = extract_profiles(&mut profiles, &mut definitions, &ops, DEFAULT_PROFILE_LIMIT);
        assert_eq!(report.added, 0);
        assert_eq!(profiles.len(), DEFAULT_PROFILE_LIMIT);
        assert!(
            definitions.is_empty(),
            "no definition is created for a profile that does not fit"
        );
    }

    #[test]
    fn migration_assigns_definitions_and_keeps_everything_else() {
        let mut definitions = Lenient::default();
        let mut profiles = Lenient::default();
        let mut a = profile(4, "A", OperationKind::Cut);
        a.settings.power = 11.0;
        a.color = "#111111".to_string();
        let mut b = profile(9, "B", OperationKind::Cut);
        b.settings.power = 22.0;
        b.color = "#222222".to_string();
        profiles.push(a);
        profiles.push(b);

        let report = migrate_profiles(&mut definitions, &mut profiles);
        assert_eq!(report.migrated, 2);
        assert_eq!(profiles.len(), 2);
        assert_eq!(profiles[0].id, 4);
        assert_eq!(profiles[1].id, 9);
        assert_eq!(profiles[0].name, "A");
        assert_eq!(profiles[1].color, "#222222");
        assert_eq!(profiles[0].settings.power, 11.0);
        assert_eq!(profiles[0].kind, OperationKind::Cut);
        assert_eq!(profiles[0].definition, profiles[1].definition);
        assert_eq!(definitions.len(), 1);

        let before = (definitions.clone(), profiles.clone());
        let again = migrate_profiles(&mut definitions, &mut profiles);
        assert_eq!(again.migrated, 0);
        assert_eq!(again.repaired, 0);
        assert_eq!(again.already_current, 2);
        assert_eq!((definitions, profiles), before);
    }

    #[test]
    fn migration_repairs_a_dangling_definition() {
        let mut definitions = Lenient::default();
        definitions.push(definition(1, Process::Laser, Strategy::Line));
        let mut profiles = Lenient::default();
        let mut p = profile(1, "P", OperationKind::Cut);
        p.definition = 99;
        profiles.push(p);
        let report = migrate_profiles(&mut definitions, &mut profiles);
        assert_eq!(report.repaired, 1);
        assert_eq!(profiles[0].definition, 1);
        assert_eq!(profiles.len(), 1);
    }

    #[test]
    fn migration_collapses_duplicate_definition_pairs_without_losing_profiles() {
        let mut definitions = Lenient::default();
        definitions.push(definition(1, Process::Laser, Strategy::Line));
        definitions.push(definition(2, Process::Laser, Strategy::Line));
        let mut profiles = Lenient::default();
        let mut a = profile(1, "A", OperationKind::Cut);
        a.definition = 1;
        let mut b = profile(2, "B", OperationKind::Cut);
        b.definition = 2;
        profiles.push(a);
        profiles.push(b);

        let report = migrate_profiles(&mut definitions, &mut profiles);
        assert_eq!(definitions.len(), 1);
        assert_eq!(report.remapped, 1);
        assert_eq!(profiles.len(), 2);
        assert_eq!(profiles[0].definition, 1);
        assert_eq!(profiles[1].definition, 1);
    }

    #[test]
    fn migration_binds_a_raster_profile_to_the_raster_definition() {
        let mut definitions = Lenient::default();
        definitions.push(definition(1, Process::Laser, Strategy::Fill));
        let mut profiles = Lenient::default();
        let mut raster = profile(1, "Raster", OperationKind::Engrave);
        raster.settings.strategy = Some(Strategy::Raster);
        raster.settings.raster = Some(Default::default());
        raster.definition = 1;
        profiles.push(raster);

        let report = migrate_profiles(&mut definitions, &mut profiles);
        assert_eq!(report.repaired, 1);
        assert_ne!(
            profiles[0].definition, 1,
            "fill definition must not be kept"
        );
        assert!(definitions.iter().any(|d| {
            d.id == profiles[0].definition
                && d.process == Process::Laser
                && d.strategy == Strategy::Raster
        }));
    }

    #[test]
    fn migration_leaves_a_guide_profile_without_a_definition() {
        let mut definitions = Lenient::default();
        let mut profiles = Lenient::default();
        profiles.push(profile(1, "Guide", OperationKind::Guide));
        let report = migrate_profiles(&mut definitions, &mut profiles);
        assert_eq!(report.unmigrated, 1);
        assert_eq!(profiles.len(), 1);
        assert_eq!(profiles[0].definition, 0);
    }

    #[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
    #[serde(default)]
    struct LenientProbe {
        definitions: Lenient<Definition>,
    }

    impl craft_settings::Settings for LenientProbe {
        const APP_ID: &'static str = "stencilcraft-lenient-test";
        const SCHEMA_VERSION: u32 = 1;
    }

    #[test]
    fn lenient_keeps_an_unreadable_entry_beside_the_readable_one() {
        let text = "definitions = [\n\
            { id = 1, process = \"laser\", strategy = \"line\" },\n\
            { id = 2, process = \"warp\", strategy = \"line\" },\n\
        ]\n";
        let doc = craft_settings::document::parse(text).expect("valid TOML");
        let (probe, errors) = craft_settings::document::deserialize_sections::<LenientProbe>(&doc);
        assert!(
            errors.is_empty(),
            "Lenient absorbs the bad entry: {errors:?}"
        );
        assert_eq!(probe.definitions.len(), 1);
        assert_eq!(probe.definitions.unreadable_len(), 1);

        let mut doc = doc;
        craft_settings::document::merge_into(&mut doc, &probe).expect("serializes");
        let text = craft_settings::document::render(&doc);
        let reparsed = craft_settings::document::parse(&text).expect("valid TOML");
        let (again, errors) =
            craft_settings::document::deserialize_sections::<LenientProbe>(&reparsed);
        assert!(errors.is_empty());
        assert_eq!(again.definitions, probe.definitions);
        assert_eq!(again.definitions.unreadable_len(), 1);
    }

    #[test]
    fn lenient_keeps_a_non_array_field_as_one_raw_entry() {
        let text = "definitions = \"not a list\"\n";
        let doc = craft_settings::document::parse(text).expect("valid TOML");
        let (probe, errors) = craft_settings::document::deserialize_sections::<LenientProbe>(&doc);
        assert!(errors.is_empty());
        assert!(probe.definitions.is_empty());
        assert_eq!(probe.definitions.unreadable_len(), 1);
    }

    #[test]
    fn new_profile_from_existing_definition() {
        let mut definitions = Lenient::default();
        let mut profiles = Lenient::default();
        let definition = ensure_definition(
            &mut definitions,
            &mut profiles,
            Process::Laser,
            Strategy::Fill,
        );
        let definitions_before = definitions.clone();

        let index = new_profile_from_definition(
            &mut definitions,
            &mut profiles,
            DefinitionChoice::Existing(definition),
            "#123456",
            DEFAULT_PROFILE_LIMIT,
        )
        .expect("an existing definition makes a profile");

        assert_eq!(index, 0);
        assert_eq!(profiles.len(), 1);
        assert_eq!(profiles[0].definition, definition);
        assert_eq!(profiles[0].kind, OperationKind::Engrave);
        assert_eq!(profiles[0].settings, OperationSettings::default());
        assert_eq!(profiles[0].color, "#123456");
        assert_eq!(profiles[0].name, "Laser · Fill");
        let stored = definitions.iter().find(|d| d.id == definition);
        assert_eq!(
            stored.map(definition_label).as_deref(),
            Some("Laser · Fill")
        );
        assert_eq!(default_profile_color(OperationKind::Engrave), "#30a46c");
        assert_eq!(definitions, definitions_before, "no definition is added");
    }

    #[test]
    fn new_profile_unknown_definition_errors() {
        let mut definitions = Lenient::default();
        let mut profiles = Lenient::default();
        definitions.push(definition(1, Process::Laser, Strategy::Line));
        let definitions_before = definitions.clone();
        let profiles_before = profiles.clone();

        let result = new_profile_from_definition(
            &mut definitions,
            &mut profiles,
            DefinitionChoice::Existing(999),
            "#000000",
            DEFAULT_PROFILE_LIMIT,
        );

        assert_eq!(result, Err(NewProfileError::UnknownDefinition));
        assert_eq!(definitions, definitions_before);
        assert_eq!(profiles, profiles_before);
    }

    #[test]
    fn new_profile_new_pair_creates_one_definition() {
        let mut definitions = Lenient::default();
        let mut profiles = Lenient::default();
        let first = new_profile_from_definition(
            &mut definitions,
            &mut profiles,
            DefinitionChoice::Pair(Process::Laser, Strategy::Fill),
            "#000000",
            DEFAULT_PROFILE_LIMIT,
        )
        .expect("a kinded pair makes a profile");
        assert_eq!(definitions.len(), 1);
        let definition = definitions[0].id;

        let second = new_profile_from_definition(
            &mut definitions,
            &mut profiles,
            DefinitionChoice::Pair(Process::Laser, Strategy::Fill),
            "#000000",
            DEFAULT_PROFILE_LIMIT,
        )
        .expect("the same pair is offered again");

        assert_eq!(first, 0);
        assert_eq!(second, 1);
        assert_eq!(definitions.len(), 1, "the pair is not duplicated");
        assert_eq!(profiles[0].definition, definition);
        assert_eq!(profiles[1].definition, definition);
    }

    #[test]
    fn new_profile_names_are_unique() {
        let mut definitions = Lenient::default();
        let mut profiles = Lenient::default();
        let definition = ensure_definition(
            &mut definitions,
            &mut profiles,
            Process::Laser,
            Strategy::Fill,
        );

        for _ in 0..3 {
            new_profile_from_definition(
                &mut definitions,
                &mut profiles,
                DefinitionChoice::Existing(definition),
                "#000000",
                DEFAULT_PROFILE_LIMIT,
            )
            .expect("an existing definition makes a profile");
        }

        let mut names: Vec<&str> = profiles.iter().map(|p| p.name.as_str()).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), 3, "three distinct names");
    }

    #[test]
    fn pair_for_settings_uses_the_stored_strategy() {
        let engrave = OperationKind::Engrave;
        let fill = OperationSettings {
            strategy: Some(Strategy::Fill),
            ..OperationSettings::default()
        };
        let raster = OperationSettings {
            strategy: Some(Strategy::Raster),
            ..OperationSettings::default()
        };
        assert_eq!(
            pair_for_settings(engrave, &fill),
            Some((Process::Laser, Strategy::Fill))
        );
        assert_eq!(
            pair_for_settings(engrave, &raster),
            Some((Process::Laser, Strategy::Raster)),
            "an Engrave stored as Raster imports as the Raster pair"
        );
        assert_eq!(
            pair_for_settings(engrave, &OperationSettings::default()),
            Some((Process::Laser, Strategy::Fill)),
            "an unset strategy keeps the kind's default pair"
        );
        let bad = OperationSettings {
            strategy: Some(Strategy::Raster),
            ..OperationSettings::default()
        };
        assert_eq!(
            pair_for_settings(OperationKind::Cut, &bad),
            None,
            "a Cut cannot store the Raster override"
        );
    }

    #[test]
    fn selectable_pairs_are_stable() {
        let pairs = selectable_pairs(&[]);
        assert_eq!(pairs.len(), 10);
        assert!(pairs.iter().all(|pair| !pair.defined));
        assert_eq!(pairs, selectable_pairs(&[]), "same input, same order");

        let order: Vec<(Process, Strategy)> = pairs
            .iter()
            .map(|pair| (pair.process, pair.strategy))
            .collect();
        assert_eq!(order[0], (Process::Laser, Strategy::Line));
        assert_eq!(order[1], (Process::Laser, Strategy::Fill));
        assert_eq!(order[2], (Process::Laser, Strategy::Raster));
        assert_eq!(order[5], (Process::Laser, Strategy::Perforate));
        assert_eq!(order[6], (Process::Pen, Strategy::Line));
        assert_eq!(order[9], (Process::Print, Strategy::Line));
        assert!(
            pairs
                .iter()
                .all(|pair| kind_for(pair.process, pair.strategy) == Some(pair.kind))
        );

        let defined = [definition(1, Process::Laser, Strategy::Fill)];
        let pairs = selectable_pairs(&defined);
        assert_eq!(pairs.len(), 10);
        assert_eq!(
            pairs
                .iter()
                .filter(|pair| pair.defined)
                .map(|pair| pair.kind)
                .collect::<Vec<_>>(),
            vec![OperationKind::Engrave]
        );
    }

    #[test]
    fn a_saved_list_over_the_limit_is_kept_whole_and_written_back() {
        let extra = 3;
        let mut text = String::from("definitions = [\n");
        for id in 1..=(DEFAULT_PROFILE_LIMIT + extra) {
            text.push_str(&format!(
                "{{ id = {id}, process = \"laser\", strategy = \"line\" }},\n"
            ));
        }
        text.push_str("\"hostile\",\n]\n");
        let doc = craft_settings::document::parse(&text).expect("valid TOML");
        let (probe, _errors) = craft_settings::document::deserialize_sections::<LenientProbe>(&doc);
        assert_eq!(probe.definitions.len(), DEFAULT_PROFILE_LIMIT + extra);
        assert_eq!(probe.definitions.unreadable_len(), 1);
        let written = serde_json::to_value(&probe.definitions).expect("serializes");
        assert_eq!(
            written.as_array().map(Vec::len),
            Some(DEFAULT_PROFILE_LIMIT + extra + 1),
            "nothing past the limit is lost on the next save"
        );
    }

    #[test]
    fn emission_label_names_the_laser_tool_and_its_strategy() {
        assert_eq!(emission_label(OperationKind::Cut), "Laser (Line)");
        assert_eq!(emission_label(OperationKind::Engrave), "Laser (Fill)");
        assert_eq!(emission_label(OperationKind::KissCut), "Laser (Kiss cut)");
        assert_eq!(emission_label(OperationKind::Perforate), "Perforate");
    }

    #[test]
    fn emission_label_uses_the_kind_alone_for_driverless_tools() {
        assert_eq!(emission_label(OperationKind::Score), "Score");
        assert_eq!(emission_label(OperationKind::Draw), "Draw");
        assert_eq!(emission_label(OperationKind::Punch), "Punch");
        assert_eq!(
            emission_label(OperationKind::PrintThenCut),
            "Print then cut"
        );
    }

    #[test]
    fn raster_pair_is_selectable_and_makes_a_raster_profile() {
        let pairs = selectable_pairs(&[]);
        let raster = pairs
            .iter()
            .find(|pair| pair.process == Process::Laser && pair.strategy == Strategy::Raster)
            .expect("laser raster pair");
        assert_eq!(raster.kind, OperationKind::Engrave);

        let mut definitions: Lenient<Definition> = Lenient::default();
        let mut profiles: Lenient<Profile> = Lenient::default();
        let index = new_profile_from_definition(
            &mut definitions,
            &mut profiles,
            DefinitionChoice::Pair(Process::Laser, Strategy::Raster),
            "#000000",
            DEFAULT_PROFILE_LIMIT,
        )
        .expect("raster profile");
        let profile = &profiles[index];
        assert_eq!(profile.kind, OperationKind::Engrave);
        assert_eq!(profile.settings.strategy, Some(Strategy::Raster));
        assert!(profile.settings.raster.is_some());
        assert_eq!(definitions[0].strategy, Strategy::Raster);
    }

    #[test]
    fn extraction_keeps_the_raster_strategy() {
        let settings = stencilcraft_doc::OperationSettings {
            strategy: Some(Strategy::Raster),
            raster: Some(Default::default()),
            ..Default::default()
        };
        let op = stencilcraft_doc::Operation {
            id: 1,
            name: "raster".to_string(),
            kind: OperationKind::Engrave,
            settings,
            color: None,
            visible: true,
            locked: false,
            members: Vec::new(),
            icon: None,
        };
        let mut definitions: Lenient<Definition> = Lenient::default();
        let mut profiles: Lenient<Profile> = Lenient::default();
        let first = extract_profiles(
            &mut profiles,
            &mut definitions,
            std::slice::from_ref(&op),
            DEFAULT_PROFILE_LIMIT,
        );
        assert_eq!(first.added, 1);
        assert_eq!(definitions[0].strategy, Strategy::Raster);
        assert_eq!(
            profiles[0].settings.strategy,
            Some(Strategy::Raster),
            "raster must not be extracted as fill"
        );
        let second = extract_profiles(
            &mut profiles,
            &mut definitions,
            &[op],
            DEFAULT_PROFILE_LIMIT,
        );
        assert_eq!(second.added, 0, "repeated extraction adds nothing");
    }
}

#[cfg(test)]
mod next_name_tests {
    use super::next_operation_name;

    #[test]
    fn a_new_document_starts_at_one() {
        assert_eq!(next_operation_name([]), "Operation 1");
    }

    #[test]
    fn the_counter_follows_the_operation_count() {
        assert_eq!(next_operation_name(["Cut", "Pase interior"]), "Operation 3");
    }

    #[test]
    fn a_collision_moves_the_counter_on() {
        assert_eq!(next_operation_name(["Operation 2", "Capa1"]), "Operation 3");
        assert_eq!(
            next_operation_name(["Operation 3", "operation 4", "Grabado"]),
            "Operation 5"
        );
    }
}
