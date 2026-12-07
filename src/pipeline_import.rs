//! Import and export the pinned Blur my Shell settings-file pipeline dictionary (GVariant a{sa{sv}}).
use crate::{
    config::{BlurMethod, BlurProfile, BlurTarget, Config, PipelineSlot, SavedPipeline},
    pipeline::Stage,
};
use gio::glib::{self, Variant, variant::ToVariant};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};

type Fields = BTreeMap<String, Variant>;
type Library = BTreeMap<String, SavedPipeline>;

pub fn bundled() -> Result<Library, String> {
    parse(include_str!("../data/bms-pipelines.gv"))
}
#[cfg(test)]
pub fn from_file(bytes: &[u8]) -> Result<Library, String> {
    Ok(read_import(bytes, false)?.presets)
}

const TARGETS: [(BlurTarget, &str, &str); 9] = [
    (BlurTarget::Panel, "panel", "panel"),
    (BlurTarget::Overview, "overview", "overview"),
    (BlurTarget::AppFolder, "app-folder", "appfolder"),
    (BlurTarget::QuickSettings, "quick-settings", "popup"),
    (BlurTarget::Calendar, "calendar", "popup"),
    (BlurTarget::RunDialog, "run-dialog", "popup"),
    (BlurTarget::WindowMenu, "window-menu", "popup"),
    (BlurTarget::Switcher, "switcher", "popup"),
    (BlurTarget::Notification, "notification", "popup"),
];
const SLOTS: [(PipelineSlot, &str); 3] = [
    (PipelineSlot::Manual, "pipeline"),
    (PipelineSlot::Light, "pipeline-light"),
    (PipelineSlot::Dark, "pipeline-dark"),
];

struct Assignment {
    target: BlurTarget,
    replace: bool,
    automatic: Option<bool>,
    links: Vec<(PipelineSlot, String)>,
}

pub struct Import {
    presets: Library,
    assignments: Vec<Assignment>,
}

impl Import {
    pub fn presets(presets: Library) -> Self {
        Self {
            presets,
            assignments: Vec::new(),
        }
    }

    pub fn apply(self, config: &mut Config) -> (usize, usize) {
        let (added, ids) = merge_presets(config, self.presets);
        let mut changed = 0;
        for assignment in self.assignments {
            let Assignment {
                target,
                automatic,
                replace,
                links,
            } = assignment;
            let mut updated = false;
            if let Some(on) = automatic {
                updated |= config.automatic_pipelines.insert(target, on) != Some(on);
            } else if replace {
                updated |= config.automatic_pipelines.remove(&target).is_some();
            }
            for (slot, _) in SLOTS {
                let dest = config.links_mut(slot);
                if let Some((_, source)) = links.iter().find(|(s, _)| *s == slot) {
                    let id = &ids[source];
                    if dest.get(&target) != Some(id) {
                        dest.insert(target, id.clone());
                        updated = true;
                    }
                } else if replace {
                    updated |= dest.remove(&target).is_some();
                }
            }
            changed += usize::from(updated);
        }
        (added, changed)
    }
}

pub fn read_import(bytes: &[u8], include_assignments: bool) -> Result<Import, String> {
    let file = glib::KeyFile::new();
    file.load_from_bytes(&glib::Bytes::from(bytes), glib::KeyFileFlags::NONE)
        .map_err(|e| e.to_string())?;
    let version = file
        .integer("general", "settings-version")
        .map_err(|e| e.to_string())?;
    if version != 10 {
        return Err(format!(
            "This importer supports Blur my Shell settings version 10. The file uses version {version}."
        ));
    }
    let presets = parse_file(
        &file
            .value("general", "pipelines")
            .map_err(|e| e.to_string())?,
        Some(&file),
    )?;
    let mut import = Import::presets(presets);
    if include_assignments {
        for (target, suffix, upstream) in TARGETS {
            let native = format!("strata-links-{suffix}");
            let replace = file.has_group(&native);
            if replace
                && file
                    .integer(&native, "version")
                    .map_err(|e| e.to_string())?
                    != 1
            {
                return Err(format!("Unsupported assignment format in {native}"));
            }
            let group = if replace { native.as_str() } else { upstream };
            if !file.has_group(group) {
                continue;
            }
            let has = |key| file.has_key(group, key).unwrap_or(false);
            let field = |key, ty| -> Result<Variant, String> {
                let raw = file.value(group, key).map_err(|e| e.to_string())?;
                Variant::parse(Some(ty), &raw).map_err(|e| format!("{group}/{key}: {e}"))
            };
            let automatic = if has("pipeline-auto-mode") {
                field("pipeline-auto-mode", glib::VariantTy::BOOLEAN)?.get::<bool>()
            } else {
                None
            };
            let mut links = Vec::new();
            for (slot, key) in SLOTS {
                if !has(key) {
                    continue;
                }
                let id = field(key, glib::VariantTy::STRING)?
                    .get::<String>()
                    .unwrap();
                if !import.presets.contains_key(&id) {
                    return Err(format!("{group}/{key} refers to missing pipeline “{id}”"));
                }
                links.push((slot, id));
            }
            import.assignments.push(Assignment {
                target,
                replace,
                automatic,
                links,
            });
        }
    }
    Ok(import)
}
fn id_ok(id: &str) -> bool {
    !id.is_empty()
        && !matches!(id, "__proto__" | "prototype" | "constructor")
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
}
fn string<'a>(fields: &'a Fields, key: &str) -> Result<&'a str, String> {
    fields
        .get(key)
        .and_then(Variant::str)
        .ok_or_else(|| format!("Missing or invalid {key}"))
}
fn param(v: &Variant) -> Result<Value, String> {
    match v.type_().as_str() {
        "b" => Ok(json!(v.get::<bool>())),
        "s" => Ok(json!(v.str())),
        "i" => Ok(json!(v.get::<i32>())),
        "u" => Ok(json!(v.get::<u32>())),
        "d" => {
            let n = v.get::<f64>().unwrap();
            if !n.is_finite() {
                return Err("Non-finite pipeline parameter".into());
            }
            Ok(if n.fract() == 0. && n.abs() <= i32::MAX as f64 {
                json!(n as i32)
            } else {
                json!(n)
            })
        }
        "(dddd)" | "ad" if v.n_children() == 4 => (0..4)
            .map(|i| param(&v.child_value(i)))
            .collect::<Result<Vec<_>, _>>()
            .map(Value::Array),
        ty => Err(format!("Unsupported pipeline parameter type {ty}")),
    }
}
fn parse(text: &str) -> Result<Library, String> {
    parse_file(text, None)
}
fn parse_file(text: &str, file: Option<&glib::KeyFile>) -> Result<Library, String> {
    let ty = glib::VariantTy::new("a{sa{sv}}").unwrap();
    let raw = Variant::parse(Some(ty), text).map_err(|e| e.to_string())?;
    let entries = raw
        .get::<BTreeMap<String, Fields>>()
        .ok_or("Invalid pipeline dictionary")?;
    if !entries.contains_key("pipeline_default") {
        return Err("The file is missing pipeline_default".into());
    }
    let mut library = Library::new();
    for (id, fields) in entries {
        if !id_ok(&id) {
            return Err(format!("Invalid pipeline ID {id}"));
        }
        let name = string(&fields, "name")?.to_owned();
        let stages = fields
            .get("effects")
            .and_then(Variant::get::<Vec<Variant>>)
            .ok_or_else(|| format!("{id}: missing effects"))?;
        let mut profile = BlurProfile {
            method: BlurMethod::DualKawase,
            radius: 0.,
            ..Default::default()
        };
        let native = file.and_then(|f| {
            ["strata-opacity", "aurora-opacity"]
                .into_iter()
                .find(|group| f.has_key(group, &id).unwrap_or(false))
                .map(|group| (f, group))
        });
        if let Some((file, group)) = native {
            profile.opacity = file
                .integer(group, &id)
                .map_err(|e| e.to_string())?
                .try_into()
                .map_err(|_| format!("{id}: invalid Strata background opacity"))?;
        }
        let mut seen = HashSet::new();
        let mut effects = Vec::new();
        for (index, item) in stages.into_iter().enumerate() {
            let fields = item
                .get::<Fields>()
                .ok_or_else(|| format!("{id}: invalid effect"))?;
            let key = string(&fields, "id")?;
            if !id_ok(key) || !seen.insert(key.to_owned()) {
                return Err(format!("{id}: invalid or repeated effect ID {key}"));
            }
            let kind = string(&fields, "type")?;
            let mut params = serde_json::Map::new();
            if let Some(p) = fields.get("params") {
                for (key, value) in p.get::<Fields>().ok_or("Invalid effect parameters")? {
                    params.insert(key, param(&value)?);
                }
            }
            let mut stage: Stage = serde_json::from_value(json!({"type":kind,"params":&params}))
                .map_err(|e| format!("{id} / {kind}: {e}"))?;
            let known = serde_json::to_value(&stage).unwrap();
            if let Some(key) = params
                .keys()
                .find(|key| known["params"].get(*key).is_none())
            {
                return Err(format!("{id} / {kind}: unsupported parameter {key}"));
            }
            stage.normalize();
            if native.is_some()
                && index == 0
                && matches!(
                    key,
                    "strata_base_gaussian"
                        | "strata_base_kawase"
                        | "aurora_base_gaussian"
                        | "aurora_base_kawase"
                )
                && let Stage::DualKawaseBlur(p) = &stage
                && p.brightness == 1.
                && p.opacity_factor == 1.
                && p.corner_radius == 0.
            {
                let method = if key.ends_with("_base_gaussian") {
                    BlurMethod::Gaussian
                } else {
                    BlurMethod::DualKawase
                };
                let (min, max) = method.radius_bounds();
                if (min..=max).contains(&p.unscaled_radius) {
                    profile.method = method;
                    profile.radius = p.unscaled_radius;
                    continue;
                }
            }
            if effects.len() == 32 {
                return Err(format!("{id} exceeds Strata’s 32-effect limit"));
            }
            effects.push(stage);
        }
        library.insert(
            id,
            SavedPipeline {
                name,
                profile: BlurProfile { effects, ..profile },
            },
        );
    }
    Ok(library)
}
fn pack_param(value: &Value) -> Result<Variant, String> {
    match value {
        Value::Bool(b) => Ok(b.to_variant()),
        Value::String(s) if !s.contains('\0') => Ok(s.to_variant()),
        Value::Number(n) => {
            if let Some(i) = n.as_i64().and_then(|n| i32::try_from(n).ok()) {
                Ok(i.to_variant())
            } else {
                Ok(n.as_f64().ok_or("Invalid pipeline number")?.to_variant())
            }
        }
        Value::Array(_) => {
            let [r, g, b, a]: [f64; 4] =
                serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
            Ok((r, g, b, a).to_variant())
        }
        _ => Err("Unsupported effect parameter in pipeline".into()),
    }
}
fn pack_stage(stage: &Stage, id: &str) -> Result<Variant, String> {
    let encoded = serde_json::to_value(stage).map_err(|e| e.to_string())?;
    let params: Fields = encoded["params"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(k, v)| Ok((k.clone(), pack_param(v)?)))
        .collect::<Result<_, String>>()?;
    Ok(Fields::from([
        (
            "type".into(),
            encoded["type"].as_str().unwrap().to_variant(),
        ),
        ("id".into(), id.to_variant()),
        ("params".into(), params.to_variant()),
    ])
    .to_variant())
}
fn pack_pipeline(preset: &SavedPipeline) -> Result<Fields, String> {
    if preset.name.contains('\0') {
        return Err("Pipeline name contains a null character".into());
    }
    let p = &preset.profile;
    let mut effects = Vec::new();
    if p.radius > 0. {
        let base = Stage::DualKawaseBlur(crate::pipeline::DualKawaseBlur {
            unscaled_radius: p.radius,
            brightness: 1.,
            ..Default::default()
        });
        let id = match p.method {
            BlurMethod::Gaussian => "strata_base_gaussian",
            BlurMethod::DualKawase => "strata_base_kawase",
        };
        effects.push(pack_stage(&base, id)?);
    }
    for (i, stage) in p.effects.iter().enumerate() {
        effects.push(pack_stage(stage, &format!("effect_{i}"))?);
    }
    Ok(Fields::from([
        ("name".into(), preset.name.to_variant()),
        ("effects".into(), effects.to_variant()),
    ]))
}
fn file_id<'a>(config: &Config, id: &'a str) -> &'a str {
    id.strip_prefix("bms-")
        .filter(|base| !config.saved_pipelines.contains_key(*base))
        .unwrap_or(id)
}

pub fn export(config: &Config) -> Result<String, String> {
    let file = glib::KeyFile::new();
    file.set_integer("general", "settings-version", 10);
    let mut entries = BTreeMap::<String, Fields>::new();
    let mut insert = |id: &str, p: &SavedPipeline| -> Result<(), String> {
        if !id_ok(id) {
            return Err(format!(
                "Pipeline “{}” has an invalid Blur my Shell ID",
                p.name
            ));
        }
        if entries.insert(id.to_owned(), pack_pipeline(p)?).is_some() {
            return Err(format!("Pipeline ID conflict: {id}"));
        }
        file.set_integer("strata-opacity", id, i32::from(p.profile.opacity));
        Ok(())
    };
    for (key, p) in &config.saved_pipelines {
        insert(file_id(config, key), p)?;
    }
    if !config
        .saved_pipelines
        .keys()
        .any(|id| file_id(config, id) == "pipeline_default")
    {
        insert(
            "pipeline_default",
            &SavedPipeline {
                name: "Default".into(),
                profile: BlurProfile {
                    method: config.blur_method,
                    radius: config.blur_radius,
                    effects: config.effects.clone(),
                    ..Default::default()
                },
            },
        )?;
    }
    file.set_value("general", "pipelines", &entries.to_variant().print(true));
    for (target, suffix, upstream) in TARGETS {
        let native = format!("strata-links-{suffix}");
        // A native group represents all three slots, including unassigned ones.
        file.set_integer(&native, "version", 1);
        let peers = || {
            TARGETS
                .iter()
                .filter(|(_, _, g)| *g == upstream)
                .map(|(t, _, _)| *t)
        };
        let auto = config.automatic_pipelines.get(&target);
        if let Some(&on) = auto {
            file.set_boolean(&native, "pipeline-auto-mode", on);
            if peers().all(|t| config.automatic_pipelines.get(&t).copied().unwrap_or(false) == on) {
                file.set_boolean(upstream, "pipeline-auto-mode", on);
            }
        }
        for (slot, key) in SLOTS {
            let links = config.links(slot);
            if let Some(id) = links.get(&target) {
                let value = file_id(config, id).to_variant().print(true);
                file.set_value(&native, key, &value);
                if peers().all(|t| links.get(&t) == Some(id)) {
                    file.set_value(upstream, key, &value);
                }
            }
        }
    }
    Ok(file.to_data().to_string())
}
#[cfg(test)]
fn add(config: &mut Config, library: Library) -> usize {
    merge_presets(config, library).0
}

fn merge_presets(config: &mut Config, library: Library) -> (usize, BTreeMap<String, String>) {
    let mut ids = BTreeMap::new();
    let mut added = 0;
    for (id, mut preset) in library {
        if config.saved_pipelines.get(&id) == Some(&preset) {
            ids.insert(id.clone(), id);
            continue;
        }
        let base = format!("bms-{id}");
        let name = preset.name.clone();
        for n in 1.. {
            let key = if n == 1 {
                base.clone()
            } else {
                format!("{base}-{n}")
            };
            if let Some(old) = config.saved_pipelines.get(&key) {
                if old.profile == preset.profile && old.name == preset.name {
                    ids.insert(id, key);
                    break;
                }
                preset.name = format!("{name} ({})", n + 1);
            } else {
                ids.insert(id, key.clone());
                config.saved_pipelines.insert(key, preset);
                added += 1;
                break;
            }
        }
    }
    (added, ids)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn assignments_round_trip_and_resolve_to_the_imported_copy() {
        let mut source = Config::default();
        add(&mut source, bundled().unwrap());
        let panel = BlurTarget::Panel;
        let day = "bms-pipeline_default_light";
        let night = "bms-pipeline_default";
        source.pipeline_links.insert(panel, day.into());
        source.light_pipeline_links.insert(panel, day.into());
        source.dark_pipeline_links.insert(panel, night.into());
        source.automatic_pipelines.insert(panel, true);
        source
            .dark_pipeline_links
            .insert(BlurTarget::Calendar, day.into());
        let raw = export(&source).unwrap();
        let file = glib::KeyFile::new();
        file.load_from_data(&raw, glib::KeyFileFlags::NONE).unwrap();
        assert_eq!(
            file.value("panel", "pipeline-light").unwrap(),
            "'pipeline_default_light'"
        );
        assert!(file.boolean("panel", "pipeline-auto-mode").unwrap());
        assert!(!file.has_key("popup", "pipeline-dark").unwrap_or(false));

        let mut dest = Config::default();
        add(&mut dest, bundled().unwrap());
        dest.saved_pipelines.get_mut(day).unwrap().profile.radius = 9.;
        dest.pipeline_links
            .insert(BlurTarget::QuickSettings, night.into());
        assert_eq!(
            read_import(raw.as_bytes(), false).unwrap().apply(&mut dest),
            (1, 0)
        );
        assert_eq!(dest.pipeline_links[&BlurTarget::QuickSettings], night);
        assert_eq!(
            read_import(raw.as_bytes(), true).unwrap().apply(&mut dest),
            (0, 3)
        );
        assert!(!dest.pipeline_links.contains_key(&BlurTarget::QuickSettings));
        assert_eq!(
            dest.dark_pipeline_links[&BlurTarget::Calendar],
            format!("{day}-2")
        );
        dest.light = true;
        assert_eq!(
            dest.blur_profile(panel).unwrap(),
            &source.saved_pipelines[day].profile
        );
        dest.light = false;
        assert_eq!(
            dest.blur_profile(panel).unwrap(),
            &source.saved_pipelines[night].profile
        );
        assert_eq!(
            read_import(raw.as_bytes(), true).unwrap().apply(&mut dest),
            (0, 0)
        );
    }

    #[test]
    fn upstream_popup_keys_apply_to_each_popup_and_ignore_absent_keys() {
        let raw = format!(
            "[general]\nsettings-version=10\npipelines={}\n[popup]\npipeline-dark='pipeline_default'\npipeline-auto-mode=true\n",
            Variant::parse(
                Some(glib::VariantTy::new("a{sa{sv}}").unwrap()),
                include_str!("../data/bms-pipelines.gv")
            )
            .unwrap()
            .print(true)
        );
        let mut cfg = Config::default();
        let (_, changed) = read_import(raw.as_bytes(), true).unwrap().apply(&mut cfg);
        assert_eq!(changed, 6);
        for (target, _, group) in TARGETS {
            if group == "popup" {
                assert_eq!(cfg.dark_pipeline_links[&target], "bms-pipeline_default");
                assert_eq!(cfg.automatic_pipelines.get(&target), Some(&true));
            } else {
                assert!(!cfg.automatic_pipelines.contains_key(&target));
            }
        }
        assert!(cfg.light_pipeline_links.is_empty());
        let folder_only = raw.replace("[popup]", "[appfolder]");
        let mut folder = Config::default();
        let (_, changed) = read_import(folder_only.as_bytes(), true).unwrap().apply(&mut folder);
        assert_eq!(changed, 1);
        assert_eq!(folder.dark_pipeline_links[&BlurTarget::AppFolder], "bms-pipeline_default");
        assert!(!folder.dark_pipeline_links.contains_key(&BlurTarget::Overview));
        let bad = raw.replace(
            "pipeline-dark='pipeline_default'",
            "pipeline-dark='missing'",
        );
        assert!(read_import(bad.as_bytes(), true).is_err());
        assert!(read_import(bad.as_bytes(), false).is_ok());
    }

    #[test]
    #[ignore = "requires compiled upstream Blur my Shell GSettings schemas"]
    fn component_file_matches_upstream_schema() {
        let source = gio::SettingsSchemaSource::default().unwrap();
        let file = glib::KeyFile::new();
        let root = "org.gnome.shell.extensions.blur-my-shell";
        let schema = source.lookup(root, true).unwrap();
        file.set_integer("general", "settings-version", 10);
        file.set_value(
            "general",
            "pipelines",
            &schema.key("pipelines").default_value().print(true),
        );
        for group in ["panel", "overview", "appfolder", "popup"] {
            let schema = source.lookup(&format!("{root}.{group}"), true).unwrap();
            for key in [
                "pipeline",
                "pipeline-light",
                "pipeline-dark",
                "pipeline-auto-mode",
            ] {
                file.set_value(group, key, &schema.key(key).default_value().print(true));
            }
        }
        let mut cfg = Config::default();
        let (_, changed) = read_import(file.to_data().as_bytes(), true)
            .unwrap()
            .apply(&mut cfg);
        assert_eq!(changed, TARGETS.len());
        let output = glib::KeyFile::new();
        output
            .load_from_data(&export(&cfg).unwrap(), glib::KeyFileFlags::NONE)
            .unwrap();
        for group in ["general", "panel", "overview", "appfolder", "popup"] {
            let id = if group == "general" {
                root.to_owned()
            } else {
                format!("{root}.{group}")
            };
            let schema = source.lookup(&id, true).unwrap();
            for key in file.keys(group).unwrap() {
                let key = schema.key(&key);
                let value = Variant::parse(
                    Some(&key.value_type()),
                    &output.value(group, &key.name()).unwrap(),
                )
                .unwrap();
                assert!(key.range_check(&value));
                if group != "general" {
                    assert_eq!(value, key.default_value());
                }
            }
        }
    }

    #[test]
    fn distinct_local_and_imported_ids_survive_export() {
        let mut cfg = Config::default();
        let preset = bundled().unwrap().remove("pipeline_default").unwrap();
        cfg.saved_pipelines.insert("same".into(), preset.clone());
        cfg.saved_pipelines.insert(
            "bms-same".into(),
            SavedPipeline {
                name: "Different".into(),
                ..preset
            },
        );
        cfg.pipeline_links
            .insert(BlurTarget::Panel, "bms-same".into());
        let bytes = export(&cfg).unwrap();
        read_import(bytes.as_bytes(), true).unwrap().apply(&mut cfg);
        assert_eq!(cfg.pipeline_links[&BlurTarget::Panel], "bms-same");
        assert_eq!(cfg.saved_pipelines["same"].name, "Default");
    }

    #[test]
    fn export_preserves_factory_and_native_profiles_and_supports_upstream_readers() {
        let mut cfg = Config::default();
        let factory = bundled().unwrap();
        add(&mut cfg, factory.clone());
        let mut p = SavedPipeline {
            name: "Dawn ’n’ dusk\n☀".into(),
            profile: BlurProfile {
                radius: 12.5,
                opacity: 73,
                ..Default::default()
            },
        };
        for _ in 0..32 {
            p.profile.effects.push(Stage::Image(crate::pipeline::Image {
                image_path: "/tmp/it’s \"glass\".png".into(),
                ..Default::default()
            }));
        }
        cfg.saved_pipelines.insert("native-id".into(), p.clone());
        let bytes = export(&cfg).unwrap();
        let restored = from_file(bytes.as_bytes()).unwrap();
        for (id, original) in factory {
            assert_eq!(restored[&id], original);
        }
        assert_eq!(restored["native-id"], p);
        assert_eq!(add(&mut cfg, restored), 0);
        let file = glib::KeyFile::new();
        file.load_from_data(&bytes, glib::KeyFileFlags::NONE)
            .unwrap();
        let raw = Variant::parse(
            Some(glib::VariantTy::new("a{sa{sv}}").unwrap()),
            &file.value("general", "pipelines").unwrap(),
        )
        .unwrap();
        let all = raw.get::<BTreeMap<String, Fields>>().unwrap();
        let stages = all["native-id"]["effects"].get::<Vec<Variant>>().unwrap();
        assert_eq!(stages.len(), 33);
        let base = stages[0].get::<Fields>().unwrap();
        assert_eq!(base["type"].str(), Some("dual_kawase_blur"));
        let params = base["params"].get::<Fields>().unwrap();
        assert_eq!(params["unscaled_radius"].get::<f64>(), Some(12.5));
        assert_eq!(params["brightness"].get::<f64>(), Some(1.));
        assert_eq!(
            from_file(export(&Config::default()).unwrap().as_bytes()).unwrap()["pipeline_default"]
                .profile
                .method,
            Config::default().blur_method
        );
    }
    #[test]
    fn imports_pinned_library_as_ordered_stages_and_preserves_user_edits() {
        let lib = bundled().unwrap();
        assert_eq!(lib.len(), 6);
        assert!(
            matches!(&lib["pipeline_default"].profile.effects[..],[Stage::DualKawaseBlur(p)] if p.unscaled_radius==30. && p.brightness==0.6)
        );
        assert!(matches!(
            &lib["pipeline_vapor_glass"].profile.effects[..],
            [
                Stage::Luminosity(_),
                Stage::Wave(_),
                Stage::Refraction(_),
                Stage::Noise(_)
            ]
        ));
        assert!(
            matches!(lib["pipeline_liquid_glass"].profile.effects.last(), Some(Stage::Noise(p)) if p.noise==0.1 && p.lightness==0.4)
        );
        let typed = glib::Variant::parse(
            Some(glib::VariantTy::new("a{sa{sv}}").unwrap()),
            include_str!("../data/bms-pipelines.gv"),
        )
        .unwrap();
        let file = format!(
            "[general]\nsettings-version=10\npipelines={}\n",
            typed.print(true)
        );
        assert_eq!(lib, from_file(file.as_bytes()).unwrap());
        let mut cfg = Config::default();
        assert_eq!(add(&mut cfg, lib.clone()), 6);
        assert_eq!(add(&mut cfg, lib.clone()), 0);
        cfg.saved_pipelines
            .get_mut("bms-pipeline_default")
            .unwrap()
            .profile
            .radius = 3.;
        assert_eq!(add(&mut cfg, lib.clone()), 1);
        assert_eq!(add(&mut cfg, lib), 0);
        assert!(cfg.pipeline_links.is_empty());
        assert!(
            from_file(
                file.replace("'dual_kawase_blur'", "'unknown_effect'")
                    .as_bytes()
            )
            .is_err()
        );
    }
}
