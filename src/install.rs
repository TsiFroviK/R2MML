use crate::catalog::{Package, PackageVersion, atomic_write, fetch_bytes, validate_component};
use anyhow::{Context, Result, bail};
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    fs,
    io::{Cursor, Read},
    path::{Path, PathBuf},
};

#[path = "compat.rs"]
mod compat;
#[cfg(any(target_os = "macos", test))]
#[path = "unity_discover.rs"]
mod unity_discover;

#[cfg(target_os = "macos")]
pub(crate) use unity_discover::discover as unity_asset_assemblies;

const PROVIDED_RUNTIME: &str = "bbepis-BepInExPack";
const MAX_ARCHIVE: u64 = 512 * 1024 * 1024;
const MAX_EXPANDED: u64 = 2 * 1024 * 1024 * 1024;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct InstalledMod {
    pub full_name: String,
    pub name: String,
    pub owner: String,
    pub version: String,
    pub enabled: bool,
    #[serde(default)]
    pub explicit: bool,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub icon: String,
    #[serde(default)]
    pub dependencies: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub macos_adapter: Option<String>,
}

fn is_adapted(package: &InstalledMod) -> bool {
    package.full_name == compat::PACK
        && package.macos_adapter.as_deref() == Some(compat::ADAPTER)
        && compat::can_adapt(&package.full_name, &package.version)
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ProfileState {
    #[serde(default)]
    pub installed: Vec<InstalledMod>,
    /// Dependencies the user explicitly chose to leave disabled while their
    /// dependents remain enabled. Missing files and incompatible versions are
    /// still errors; this only records the user's enabled-state choice.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub disabled_dependency_overrides: BTreeSet<String>,
}

impl ProfileState {
    pub fn load(profile: &Path) -> Result<Self> {
        let file = profile.join("profile.json");
        if !file.exists() {
            return Ok(Self::default());
        }
        let state: Self = serde_json::from_slice(&fs::read(file)?)?;
        let mut names = BTreeSet::new();
        for package in &state.installed {
            validate_component(&package.full_name)?;
            Version::parse(&package.version)?;
            if !names.insert(&package.full_name) {
                bail!("Duplicate installed package: {}", package.full_name);
            }
        }
        for name in &state.disabled_dependency_overrides {
            validate_component(name)?;
            if !state.installed.iter().any(|p| p.full_name == *name && !p.enabled) {
                bail!("Disabled dependency override does not name a disabled installed mod: {name}");
            }
        }
        Ok(state)
    }
    fn save(&self, profile: &Path) -> Result<()> {
        atomic_write(
            &profile.join("profile.json"),
            &serde_json::to_vec_pretty(self)?,
        )
    }
}

#[derive(Clone, Debug)]
pub struct PlannedPackage {
    pub package: Package,
    pub version: PackageVersion,
}
#[derive(Clone, Debug)]
pub struct InstallPlan {
    pub packages: Vec<PlannedPackage>,
}

#[derive(Clone, Debug)]
pub struct ModUpdate {
    pub full_name: String,
    pub name: String,
    pub installed_version: String,
    pub latest_version: String,
    pub versions: Vec<String>,
}

pub fn mod_updates(state: &ProfileState, catalog: &[Package]) -> Vec<ModUpdate> {
    let installed: BTreeMap<_, _> = state
        .installed
        .iter()
        .map(|package| (package.full_name.as_str(), package))
        .collect();
    let mut updates = Vec::new();
    for package in catalog {
        let Some(current) = installed.get(package.full_name.as_str()) else {
            continue;
        };
        if package.full_name == PROVIDED_RUNTIME {
            continue;
        }
        let Ok(current_version) = Version::parse(&current.version) else {
            continue;
        };
        let mut versions: Vec<_> = package
            .versions
            .iter()
            .filter(|release| release.is_active && compat::can_adapt(&package.full_name, &release.version_number))
            .filter_map(|release| Version::parse(&release.version_number).ok())
            .filter(|version| *version > current_version)
            .collect();
        versions.sort_unstable_by(|a, b| b.cmp(a));
        versions.dedup();
        let versions: Vec<_> = versions.iter().map(Version::to_string).collect();
        if let Some(latest) = versions.first() {
            updates.push(ModUpdate {
                full_name: package.full_name.clone(),
                name: package.name.clone(),
                installed_version: current.version.clone(),
                latest_version: latest.clone(),
                versions,
            });
        }
    }
    updates.sort_by_cached_key(|package| package.name.to_lowercase());
    updates
}

pub fn dependency(reference: &str) -> Result<(String, Version)> {
    let (name, version) = reference
        .rsplit_once('-')
        .context("Dependency has no version")?;
    validate_component(name)?;
    if !name.contains('-') {
        bail!("Dependency has no owner: {reference}");
    }
    Ok((
        name.to_string(),
        Version::parse(version).with_context(|| format!("Invalid dependency: {reference}"))?,
    ))
}

/// The selected version is pinned. Dependency strings are minimum versions;
/// an already installed newer version is retained instead of downgraded.
#[cfg(test)]
fn plan_install(
    package: &Package,
    version: &str,
    catalog: &[Package],
    profile: &Path,
) -> Result<InstallPlan> {
    let state = ProfileState::load(profile)?;
    let root = select_release(package, version)?;
    plan_selected([root], catalog, &state)
}

fn select_release(package: &Package, version: &str) -> Result<PlannedPackage> {
    let root_version = package
        .version(version)
        .with_context(|| format!("{} {version} is unavailable", package.name))?;
    anyhow::ensure!(
        compat::can_adapt(&package.full_name, version),
        "{} {version} has no verified macOS adapter",
        package.name
    );
    Ok(PlannedPackage { package: package.clone(), version: root_version.clone() })
}

fn plan_selected(
    roots: impl IntoIterator<Item = PlannedPackage>,
    catalog: &[Package],
    state: &ProfileState,
) -> Result<InstallPlan> {
    let catalog: BTreeMap<&str, &Package> =
        catalog.iter().map(|p| (p.full_name.as_str(), p)).collect();
    let existing: BTreeMap<&str, &InstalledMod> = state
        .installed
        .iter()
        .map(|p| (p.full_name.as_str(), p))
        .collect();
    let mut selected: BTreeMap<String, PlannedPackage> =
        roots.into_iter().map(|root| (root.package.full_name.clone(), root)).collect();
    let pinned: BTreeMap<_, _> = selected
        .iter()
        .map(|(name, root)| Ok((name.clone(), Version::parse(&root.version.version_number)?)))
        .collect::<Result<_>>()?;
    let mut existing_requirements: BTreeMap<String, Version> = BTreeMap::new();
    let mut queue: VecDeque<String> = selected.keys().cloned().collect();
    // Existing enabled mods constrain a version change, so an update cannot
    // silently leave another enabled package with an unsatisfied dependency.
    for installed in state
        .installed
        .iter()
        .filter(|p| p.enabled && !pinned.contains_key(&p.full_name))
    {
        for dep in &installed.dependencies {
            let (name, minimum) = dependency(dep)?;
            // An unrelated installation must not silently undo a confirmed
            // "disable only" choice. New packages' own requirements below
            // still install and enable the dependencies they need.
            if state.disabled_dependency_overrides.contains(&name) {
                continue;
            }
            existing_requirements
                .entry(name)
                .and_modify(|v| *v = v.clone().max(minimum.clone()))
                .or_insert(minimum);
        }
    }
    for (name, version) in &pinned {
        if let Some(minimum) = existing_requirements.get(name)
            && version < minimum
        {
            bail!("{name} {minimum} is required by an enabled mod; selected version is {version}");
        }
    }

    // Constraints from unrelated mods only affect packages in this plan.
    // An obsolete catalog entry should never prevent an independent update.
    let mut requirements: BTreeMap<String, Version> = BTreeMap::new();
    let mut iterations = 0;
    loop {
        while let Some(name) = queue.pop_front() {
            iterations += 1;
            if iterations > 10_000 || selected.len() > 1000 {
                bail!("Dependency graph is too large");
            }
            let current = &selected[&name];
            // The native macOS BepInEx runtime is the provider for this Windows
            // distribution. Its bundled fork-specific extras are not implied
            // by that substitution; normal mods' direct requirements still are.
            if name == PROVIDED_RUNTIME {
                continue;
            }
            for dep in package_dependencies(&name, &current.version) {
                let (name, mut minimum) = dependency(&dep)?;
                if let Some(existing) = existing_requirements.get(&name)
                    && *existing > minimum
                {
                    minimum = existing.clone();
                }
                requirements
                    .entry(name)
                    .and_modify(|v| *v = v.clone().max(minimum.clone()))
                    .or_insert(minimum);
            }
        }
        let mut changed = false;
        for (name, minimum) in &requirements {
            if let Some(version) = pinned.get(name)
                && version < minimum
            {
                bail!(
                    "{} {} is required by a package in this plan; selected version is {}",
                    name,
                    minimum,
                    version
                );
            }
            if selected.get(name).is_some_and(|p| {
                Version::parse(&p.version.version_number).is_ok_and(|v| v >= *minimum)
            }) {
                continue;
            }
            let dependency_package = catalog
                .get(name.as_str())
                .with_context(|| format!("Dependency not found: {name}"))?;
            let existing_version = existing
                .get(name.as_str())
                .and_then(|p| Version::parse(&p.version).ok());
            let reusable = existing_version
                .filter(|v| v >= minimum)
                .filter(|v| compat::can_adapt(name, &v.to_string()))
                .and_then(|v| dependency_package.version(&v.to_string()));
            let version = reusable
                .or_else(|| {
                    dependency_package
                        .versions
                        .iter()
                        .filter(|v| v.is_active && compat::can_adapt(name, &v.version_number))
                        .filter_map(|v| {
                            Version::parse(&v.version_number)
                                .ok()
                                .map(|parsed| (parsed, v))
                        })
                        .filter(|(parsed, _)| parsed >= minimum)
                        .max_by(|(a, _), (b, _)| a.cmp(b))
                        .map(|(_, v)| v)
                })
                .with_context(|| {
                    if name == compat::PACK {
                        format!("No macOS-adapted version of {name} satisfies {minimum}")
                    } else {
                        format!("No version of {name} satisfies {minimum}")
                    }
                })?;
            selected.insert(
                name.clone(),
                PlannedPackage {
                    package: (*dependency_package).clone(),
                    version: version.clone(),
                },
            );
            queue.push_back(name.clone());
            changed = true;
        }
        if !changed {
            break;
        }
    }
    // Cycles are allowed in Thunderstore's package metadata. The monotonic
    // version constraints above converge without recursive traversal.
    Ok(InstallPlan {
        packages: selected.into_values().collect(),
    })
}

fn package_dependencies(name: &str, version: &PackageVersion) -> Vec<String> {
    if name == PROVIDED_RUNTIME {
        return Vec::new();
    }
    let mut dependencies = version.dependencies.clone();
    compat::add_dependencies(name, &version.version_number, &mut dependencies);
    dependencies
}

fn archive_for(version: &PackageVersion, cache: &Path) -> Result<Vec<u8>> {
    validate_component(&version.full_name)?;
    let file = cache
        .join("downloads")
        .join(format!("{}.zip", version.full_name));
    let digest_file = file.with_extension("sha256");
    if let (Ok(bytes), Ok(digest)) = (fs::read(&file), fs::read_to_string(&digest_file)) {
        if format!("{:x}", Sha256::digest(&bytes)) == digest.trim() {
            return Ok(bytes);
        }
    }
    let bytes = fetch_bytes(&version.download_url, MAX_ARCHIVE)?;
    if version.file_size > 0 && version.file_size != bytes.len() as u64 {
        bail!(
            "Archive size differs from Thunderstore metadata: {}",
            version.full_name
        );
    }
    atomic_write(&file, &bytes)?;
    atomic_write(
        &digest_file,
        format!("{:x}\n", Sha256::digest(&bytes)).as_bytes(),
    )?;
    Ok(bytes)
}

fn safe_member(name: &str) -> Result<PathBuf> {
    let name = name.replace('\\', "/");
    if name.is_empty() || name.starts_with('/') || name.contains(':') || name.contains('\0') {
        bail!("Unsafe archive path: {name}");
    }
    let mut path = PathBuf::new();
    let components: Vec<_> = name.trim_end_matches('/').split('/').collect();
    if components.len() > 64 || name.len() > 4096 {
        bail!("Archive path is too long");
    }
    for component in components {
        if component.is_empty() || component == "." || component == ".." {
            bail!("Unsafe archive path: {name}");
        }
        if component.len() > 255 {
            bail!("Archive path component is too long");
        }
        path.push(component);
    }
    Ok(path)
}

fn extract_archive(bytes: &[u8], destination: &Path) -> Result<()> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes))?;
    if archive.len() > 25_000 {
        bail!("Archive has too many entries");
    }
    let mut expanded = 0u64;
    let mut paths = BTreeSet::new();
    for index in 0..archive.len() {
        let mut member = archive.by_index(index)?;
        let relative = safe_member(member.name())?;
        if let Some(mode) = member.unix_mode() {
            let kind = mode & 0o170000;
            if kind != 0 && kind != 0o100000 && kind != 0o040000 {
                bail!("Archive contains a link or special file: {}", member.name());
            }
        }
        if member.is_dir() {
            continue;
        }
        let normalized = relative.to_string_lossy().to_lowercase();
        if !paths.insert(normalized) {
            bail!("Archive contains duplicate paths: {}", member.name());
        }
        expanded = expanded
            .checked_add(member.size())
            .context("Archive size overflow")?;
        if expanded > MAX_EXPANDED {
            bail!("Expanded archive exceeds 2 GiB");
        }
        let target = destination.join(relative);
        fs::create_dir_all(target.parent().unwrap())?;
        let mut output = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(target)?;
        std::io::copy(&mut member, &mut output)?;
    }
    Ok(())
}

pub fn install(
    package: &Package,
    version: &str,
    catalog: &[Package],
    profile: &Path,
    cache: &Path,
    progress: impl Fn(&str),
) -> Result<ProfileState> {
    let state = ProfileState::load(profile)?;
    let root = select_release(package, version)?;
    let plan = plan_selected([root], catalog, &state)?;
    apply_plan(plan, state, profile, cache, progress, InstallMode::Install {
        explicit_root: &package.full_name,
    })
}

pub fn update_mods(
    requested: &[(String, String)],
    catalog: &[Package],
    profile: &Path,
    cache: &Path,
    progress: impl Fn(&str),
) -> Result<ProfileState> {
    let state = ProfileState::load(profile)?;
    anyhow::ensure!(!requested.is_empty(), "No mods selected for updating");
    let mut roots = Vec::new();
    for (name, version) in requested {
        let current = state.installed.iter().find(|item| item.full_name == *name)
            .with_context(|| format!("{name} is no longer installed"))?;
        anyhow::ensure!(name != PROVIDED_RUNTIME, "BepInEx is supplied by the macOS runtime");
        anyhow::ensure!(Version::parse(version)? > Version::parse(&current.version)?,
                        "{name} {version} is not newer than the installed version");
        let package = catalog.iter().find(|item| item.full_name == *name)
            .with_context(|| format!("{name} is no longer in the catalog"))?;
        roots.push(select_release(package, version)?);
    }
    let plan = plan_selected(roots, catalog, &state)?;
    apply_plan(plan, state, profile, cache, progress, InstallMode::Update)
}

#[derive(Clone, Copy)]
enum InstallMode<'a> {
    Install { explicit_root: &'a str },
    Update,
}

fn apply_plan(
    plan: InstallPlan,
    mut state: ProfileState,
    profile: &Path,
    cache: &Path,
    progress: impl Fn(&str),
    mode: InstallMode<'_>,
) -> Result<ProfileState> {
    let packages = profile.join("packages");
    fs::create_dir_all(&packages)?;
    for item in &plan.packages {
        validate_component(&item.package.full_name)?;
        validate_component(&item.version.full_name)?;
        progress(&item.version.full_name);
        let mut macos_adapter = None;
        if item.package.full_name != PROVIDED_RUNTIME {
            let destination = packages.join(&item.version.full_name);
            if !destination.join(".r2mml-complete").is_file() {
                if destination.exists() {
                    bail!("Incomplete package directory: {}", destination.display());
                }
                let temporary = tempfile::Builder::new()
                    .prefix(".install-")
                    .tempdir_in(&packages)?;
                extract_archive(&archive_for(&item.version, cache)?, temporary.path())?;
                if item.package.full_name == compat::PACK {
                    compat::prepare_pack(profile, temporary.path(), &item.version.version_number)?;
                }
                fs::write(
                    temporary.path().join(".r2mml-complete"),
                    &item.version.full_name,
                )?;
                fs::rename(temporary.path(), &destination)?;
            } else if item.package.full_name == compat::PACK {
                compat::prepare_pack(profile, &destination, &item.version.version_number)?;
            }
            if item.package.full_name == compat::PACK {
                macos_adapter = Some(compat::ADAPTER.into());
            }
        }
        let previous = state.installed.iter().find(|p| p.full_name == item.package.full_name);
        let (enabled, explicit) = match mode {
            InstallMode::Install { explicit_root } => (
                true,
                explicit_root == item.package.full_name || previous.is_some_and(|p| p.explicit),
            ),
            InstallMode::Update => (
                previous.is_some_and(|p| p.enabled),
                previous.is_some_and(|p| p.explicit),
            ),
        };
        let installed = InstalledMod {
            full_name: item.package.full_name.clone(),
            name: item.package.name.clone(),
            owner: item.package.owner.clone(),
            version: item.version.version_number.clone(),
            enabled,
            explicit,
            description: item.version.description.clone(),
            icon: item.version.icon.clone(),
            dependencies: package_dependencies(&item.package.full_name, &item.version),
            macos_adapter,
        };
        state
            .installed
            .retain(|p| p.full_name != installed.full_name);
        if enabled {
            state.disabled_dependency_overrides.remove(&installed.full_name);
        }
        state.installed.push(installed);
    }
    if matches!(mode, InstallMode::Update) {
        enable_update_dependencies(&mut state)?;
    }
    state
        .installed
        .sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    validate_enabled_dependencies(&state)?;
    state.save(profile)?;
    Ok(state)
}

fn enable_update_dependencies(state: &mut ProfileState) -> Result<()> {
    // Keep existing switches and intentional overrides. Activate the graph
    // newly required by enabled mods, including newly installed dependencies.
    let indexes: BTreeMap<_, _> = state.installed.iter().enumerate()
        .map(|(index, package)| (package.full_name.clone(), index))
        .collect();
    let mut pending: VecDeque<_> = state.installed.iter().enumerate()
        .filter_map(|(index, package)| package.enabled.then_some(index)).collect();
    while let Some(index) = pending.pop_front() {
        let dependencies = state.installed[index].dependencies.clone();
        for reference in dependencies {
            let (name, _) = dependency(&reference)?;
            if state.disabled_dependency_overrides.contains(&name) {
                continue;
            }
            if let Some(&dependency_index) = indexes.get(&name)
                && !state.installed[dependency_index].enabled
            {
                state.installed[dependency_index].enabled = true;
                pending.push_back(dependency_index);
            }
        }
    }
    Ok(())
}

/// Add compatibility dependencies to profiles created by earlier releases.
/// Fetch the catalog only if the profile needs to install a package.
pub fn prepare_compatibility(
    profile: &Path,
    cache: &Path,
    progress: impl Fn(&str),
) -> Result<Option<ProfileState>> {
    let mut state = ProfileState::load(profile)?;
    let mut changed = false;
    let mut roots = Vec::new();
    for index in 0..state.installed.len() {
        let selected = &state.installed[index];
        if !selected.enabled {
            continue;
        }
        let mut required = Vec::new();
        compat::add_dependencies(&selected.full_name, &selected.version, &mut required);
        let mut missing_metadata = Vec::new();
        let mut needs_install = false;
        for requirement in required {
            let (name, minimum) = dependency(&requirement)?;
            let available = state.installed.iter().any(|package| {
                package.full_name == name
                    && (package.enabled || state.disabled_dependency_overrides.contains(&name))
                    && compat::can_adapt(&package.full_name, &package.version)
                    && Version::parse(&package.version).is_ok_and(|version| version >= minimum)
            });
            needs_install |= !available;
            if !selected.dependencies.contains(&requirement) {
                missing_metadata.push(requirement);
            }
        }
        if needs_install {
            roots.push((selected.full_name.clone(), selected.version.clone()));
        } else if !missing_metadata.is_empty() {
            state.installed[index].dependencies.extend(missing_metadata);
            changed = true;
        }
    }
    if let Some(package) = state.installed.iter_mut().find(|p| p.enabled && p.full_name == compat::PACK) {
        if !is_adapted(package) {
            let source = profile.join("packages")
                .join(format!("{}-{}", package.full_name, package.version));
            compat::prepare_pack(profile, &source, &package.version)?;
            package.macos_adapter = Some(compat::ADAPTER.into());
            changed = true;
        }
    }
    if !roots.is_empty() {
        let catalog = crate::catalog::fetch_catalog(cache)?;
        let mut selected = Vec::new();
        for (name, version) in roots {
            let package = catalog.iter().find(|package| package.full_name == name)
                .with_context(|| format!("{name} is missing from the Thunderstore catalog"))?;
            selected.push(select_release(package, &version)?);
        }
        let plan = plan_selected(selected, &catalog, &state)?;
        return apply_plan(plan, state, profile, cache, progress, InstallMode::Update).map(Some);
    }
    if changed {
        validate_enabled_dependencies(&state)?;
        state.save(profile)?;
    }
    Ok(changed.then_some(state))
}

fn validate_enabled_dependencies(state: &ProfileState) -> Result<()> {
    for package in state.installed.iter().filter(|p| p.enabled) {
        for dependency_string in &package.dependencies {
            let (name, required) = dependency(dependency_string)?;
            let installed = state
                .installed
                .iter()
                .find(|p| p.full_name == name)
                .with_context(|| format!("{} requires enabled dependency {name}", package.name))?;
            if !installed.enabled && !state.disabled_dependency_overrides.contains(&name) {
                bail!("{} requires enabled dependency {name}", package.name);
            }
            if Version::parse(&installed.version)? < required {
                bail!("{} requires {name} {required}", package.name);
            }
        }
    }
    Ok(())
}

pub fn toggle(profile: &Path, full_name: &str, enabled: bool) -> Result<ProfileState> {
    let mut state = ProfileState::load(profile)?;
    let root = state
        .installed
        .iter()
        .position(|p| p.full_name == full_name)
        .context("Mod is not installed")?;
    let mut affected = BTreeSet::from([root]);
    if enabled {
        let by_name: BTreeMap<&str, usize> = state
            .installed
            .iter()
            .enumerate()
            .map(|(index, package)| (package.full_name.as_str(), index))
            .collect();
        let mut queue = VecDeque::from([root]);
        // Include enabled intermediates as well: an explicit "disable only"
        // choice may have left one of their dependencies disabled. Visiting
        // each installed package once also handles cycles and shared edges.
        while let Some(index) = queue.pop_front() {
            let package = &state.installed[index];
            for reference in &package.dependencies {
                let (name, _) = dependency(reference)?;
                let dependency_index = *by_name.get(name.as_str())
                    .with_context(|| format!("{} requires installed dependency {name}", package.name))?;
                if affected.insert(dependency_index) {
                    queue.push_back(dependency_index);
                }
            }
        }
    }
    for index in affected {
        let package = &mut state.installed[index];
        package.enabled = enabled;
        state.disabled_dependency_overrides.remove(&package.full_name);
    }
    // Validate the entire resulting profile before saving any changes.
    validate_enabled_dependencies(&state)?;
    state.save(profile)?;
    Ok(state)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DisableMode {
    AllDependents,
    OnlySelected,
}

/// The selected mod followed by its enabled reverse-dependency closure.
/// Disabled dependents do not participate, and each mod appears once even
/// when metadata contains cycles or shared dependencies.
pub fn disable_plan(state: &ProfileState, full_name: &str) -> Result<Vec<String>> {
    if !state.installed.iter().any(|p| p.full_name == full_name) {
        bail!("Mod is not installed");
    }
    let mut reverse: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for package in state.installed.iter().filter(|p| p.enabled) {
        for reference in &package.dependencies {
            let (name, _) = dependency(reference)?;
            reverse.entry(name).or_default().insert(package.full_name.clone());
        }
    }
    let mut affected = BTreeSet::from([full_name.to_owned()]);
    let mut queue = VecDeque::from([full_name.to_owned()]);
    while let Some(name) = queue.pop_front() {
        if let Some(dependents) = reverse.get(&name) {
            for dependent in dependents {
                if affected.insert(dependent.clone()) {
                    queue.push_back(dependent.clone());
                }
            }
        }
    }
    affected.remove(full_name);
    Ok(std::iter::once(full_name.to_owned()).chain(affected).collect())
}

/// Recompute the affected mods from the current profile and commit one update.
pub fn disable(profile: &Path, full_name: &str, mode: DisableMode) -> Result<ProfileState> {
    let mut state = ProfileState::load(profile)?;
    let plan = disable_plan(&state, full_name)?;
    let affected: BTreeSet<&str> = match mode {
        DisableMode::AllDependents => plan.iter().map(String::as_str).collect(),
        DisableMode::OnlySelected => BTreeSet::from([full_name]),
    };
    for package in &mut state.installed {
        if affected.contains(package.full_name.as_str()) {
            package.enabled = false;
            state.disabled_dependency_overrides.remove(&package.full_name);
        }
    }
    if mode == DisableMode::OnlySelected && plan.len() > 1 {
        state.disabled_dependency_overrides.insert(full_name.to_owned());
    }
    validate_enabled_dependencies(&state)?;
    state.save(profile)?;
    Ok(state)
}

pub fn remove(profile: &Path, full_name: &str) -> Result<ProfileState> {
    let mut state = ProfileState::load(profile)?;
    if state.installed.iter().any(|p| {
        p.full_name != full_name
            && p.dependencies
                .iter()
                .any(|dep| dependency(dep).is_ok_and(|(name, _)| name == full_name))
    }) {
        bail!("Other installed mods depend on {full_name}; remove them first");
    }
    state.installed.retain(|p| p.full_name != full_name);
    state.disabled_dependency_overrides.remove(full_name);
    state.save(profile)?;
    Ok(state)
}

fn is_managed_pe(path: &Path) -> Result<bool> {
    let bytes = fs::read(path)?;
    if !bytes.starts_with(b"MZ") {
        return Ok(false);
    }
    let read_u32 = |offset: usize| -> Option<u32> {
        bytes
            .get(offset..offset + 4)
            .map(|v| u32::from_le_bytes(v.try_into().unwrap()))
    };
    let pe = read_u32(0x3c).context("Invalid PE header")? as usize;
    if bytes.get(pe..pe + 4) != Some(b"PE\0\0") {
        return Ok(false);
    }
    let optional = pe + 24;
    let directory = match bytes.get(optional..optional + 2) {
        Some([0x0b, 0x01]) => optional + 96,
        Some([0x0b, 0x02]) => optional + 112,
        _ => return Ok(false),
    };
    Ok(read_u32(directory + 14 * 8).unwrap_or(0) != 0
        && read_u32(directory + 14 * 8 + 4).unwrap_or(0) >= 0x48)
}

fn list_files(root: &Path, directory: &Path, output: &mut Vec<PathBuf>) -> Result<()> {
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_symlink() {
            bail!(
                "Package contains a symbolic link: {}",
                entry.path().display()
            );
        }
        if kind.is_dir() {
            list_files(root, &entry.path(), output)?;
        } else if kind.is_file() {
            if is_apple_double(&entry.path())? {
                continue;
            }
            output.push(entry.path().strip_prefix(root)?.to_owned());
        } else {
            bail!("Package contains a special file");
        }
    }
    Ok(())
}

fn is_apple_double(path: &Path) -> Result<bool> {
    if !path.file_name().is_some_and(|name| name.to_string_lossy().starts_with("._")) {
        return Ok(false);
    }
    let mut magic = [0; 4];
    match fs::File::open(path)?.read_exact(&mut magic) {
        Ok(()) => Ok(magic == [0x00, 0x05, 0x16, 0x07]),
        Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => Ok(false),
        Err(error) => Err(error.into()),
    }
}

fn mapped_path(relative: &Path, package: &str) -> Result<Option<PathBuf>> {
    let components: Vec<String> = relative
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    let name = components
        .last()
        .context("Empty package path")?
        .to_lowercase();
    if name == ".r2mml-complete"
        || matches!(
            name.as_str(),
            "manifest.json"
                | "icon.png"
                | "readme.md"
                | "changelog.md"
                | "license"
                | "license.txt"
                | "license.md"
        )
    {
        return Ok(None);
    }
    let start = components
        .iter()
        .position(|p| p.eq_ignore_ascii_case("BepInEx"))
        .map(|i| i + 1)
        .unwrap_or(0);
    let parts = &components[start..];
    if parts.is_empty() {
        return Ok(None);
    }
    let category = parts[0].to_lowercase();
    if category == "core" {
        bail!("{package} attempts to replace the manager's macOS runtime");
    }
    if matches!(
        category.as_str(),
        "plugins" | "patchers" | "monomod" | "config"
    ) {
        let mut path = PathBuf::from(category);
        // Preserve each package's relative layout but isolate plugin/patcher
        // roots to prevent two unrelated packages from overwriting one another.
        if !parts[0].eq_ignore_ascii_case("config") {
            path.push(package);
        }
        for part in &parts[1..] {
            path.push(part);
        }
        return Ok(Some(path));
    }
    if matches!(
        name.as_str(),
        "winhttp.dll"
            | "winmm.dll"
            | "version.dll"
            | "doorstop_config.ini"
            | ".doorstop_version"
            | "run_bepinex.sh"
    ) || name.ends_with(".exe")
        || name.ends_with(".bat")
        || name.ends_with(".cmd")
    {
        return Ok(None);
    }
    let mut path = PathBuf::from("plugins");
    path.push(package);
    for part in parts {
        path.push(part);
    }
    Ok(Some(path))
}

/// Rebuild active plugin trees only immediately before a manager-owned launch.
/// Runtime core, configuration and game files are never replaced here.
pub fn materialize(profile: &Path) -> Result<PathBuf> {
    let state = ProfileState::load(profile)?;
    validate_enabled_dependencies(&state)?;
    fs::create_dir_all(profile)?;
    let bepinex = profile.join("BepInEx");
    fs::create_dir_all(&bepinex)?;
    let temporary = tempfile::Builder::new()
        .prefix(".active-")
        .tempdir_in(profile)?;
    let mut outputs = BTreeSet::new();
    for package in state
        .installed
        .iter()
        .filter(|p| p.enabled && p.full_name != PROVIDED_RUNTIME)
    {
        let source = profile
            .join("packages")
            .join(format!("{}-{}", package.full_name, package.version));
        if !source.join(".r2mml-complete").is_file() {
            bail!("Package files are missing: {}", package.full_name);
        }
        let mut files = Vec::new();
        list_files(&source, &source, &mut files)?;
        let adapted = if package.full_name == compat::PACK {
            Some(compat::prepare_pack(profile, &source, &package.version)?)
        } else {
            None
        };
        for relative in files {
            let Some(mapped) = mapped_path(&relative, &package.full_name)? else {
                continue;
            };
            let from = source.join(&relative);
            if relative
                .extension()
                .is_some_and(|v| v.eq_ignore_ascii_case("dll"))
                && !is_managed_pe(&from)?
            {
                bail!(
                    "{} contains a native Windows DLL ({}) and cannot run on macOS; disable this mod",
                    package.name,
                    relative.display()
                );
            }
            let key = mapped.to_string_lossy().to_lowercase();
            if !outputs.insert(key) {
                bail!("Conflicting mod files: {}", mapped.display());
            }
            let target = temporary.path().join(mapped);
            fs::create_dir_all(target.parent().unwrap())?;
            let from = if relative == Path::new(compat::DLL) {
                adapted.as_deref().unwrap_or(&from)
            } else {
                &from
            };
            fs::copy(from, target)?;
        }
    }
    // User configuration survives toggles and updates; packages only seed
    // missing defaults. All validation finishes before touching active trees.
    let configs = temporary.path().join("config");
    if configs.is_dir() {
        let mut files = Vec::new();
        list_files(&configs, &configs, &mut files)?;
        for relative in files {
            let target = bepinex.join("config").join(&relative);
            if !target.exists() {
                fs::create_dir_all(target.parent().unwrap())?;
                fs::copy(configs.join(relative), target)?;
            }
        }
    }
    let mut swapped: Vec<(PathBuf, PathBuf, bool)> = Vec::new();
    let result = (|| -> Result<()> {
        for category in ["plugins", "patchers", "monomod"] {
            let staged = temporary.path().join(category);
            fs::create_dir_all(&staged)?;
            let target = bepinex.join(category);
            let backup = temporary.path().join(format!(".previous-{category}"));
            let existed = target.exists();
            if existed {
                fs::rename(&target, &backup)?;
            }
            swapped.push((target.clone(), backup, existed));
            fs::rename(staged, target)?;
        }
        Ok(())
    })();
    if let Err(error) = result {
        for (target, backup, existed) in swapped.into_iter().rev() {
            if target.exists() {
                fs::remove_dir_all(&target)?;
            }
            if existed {
                fs::rename(backup, target)?;
            }
        }
        return Err(error);
    }
    Ok(bepinex)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    #[test]
    #[ignore = "Downloads the live Thunderstore catalog and two mod packages"]
    fn live_propersave_install_and_materialize() {
        let dir = tempfile::tempdir().unwrap();
        let cache = std::env::var_os("R2MML_TEST_CACHE")
            .map(PathBuf::from)
            .unwrap_or_else(|| dir.path().join("cache"));
        let catalog = crate::catalog::fetch_catalog(&cache).unwrap();
        let package = catalog
            .iter()
            .find(|p| p.full_name == "KingEnderBrine-ProperSave")
            .unwrap();
        let profile = dir.path().join("profile");
        let installed = install(package, "3.1.3", &catalog, &profile, &cache, |p| {
            println!("Installing {p}")
        })
        .unwrap();
        assert_eq!(installed.installed.len(), 3);
        let runtime = installed
            .installed
            .iter()
            .find(|p| p.full_name == PROVIDED_RUNTIME)
            .unwrap();
        assert!(runtime.dependencies.is_empty());
        let active = materialize(&profile).unwrap();
        let mut files = Vec::new();
        list_files(&active, &active, &mut files).unwrap();
        assert!(
            files
                .iter()
                .any(|p| p.file_name().is_some_and(|n| n == "ProperSave.dll"))
        );
        assert!(files.iter().any(|p| {
            p.file_name()
                .is_some_and(|n| n == "BepInEx.MonoMod.HookGenPatcher.dll")
        }));
        assert!(!active.join("core").exists());
        let config = active.join("config/user-settings.cfg");
        fs::create_dir_all(config.parent().unwrap()).unwrap();
        fs::write(&config, b"preserve").unwrap();
        toggle(&profile, &package.full_name, false).unwrap();
        materialize(&profile).unwrap();
        let mut disabled_files = Vec::new();
        list_files(&active, &active, &mut disabled_files).unwrap();
        assert!(
            !disabled_files
                .iter()
                .any(|p| p.file_name().is_some_and(|n| n == "ProperSave.dll"))
        );
        assert_eq!(fs::read(config).unwrap(), b"preserve");
        println!(
            "Live catalog packages: {}; installed profile: {}",
            catalog.len(),
            serde_json::to_string(&installed).unwrap()
        );
    }
    fn package(name: &str, versions: &[(&str, &[&str])]) -> Package {
        Package {
            full_name: format!("Test-{name}"),
            name: name.into(),
            owner: "Test".into(),
            versions: versions
                .iter()
                .map(|(v, deps)| PackageVersion {
                    name: name.into(),
                    full_name: format!("Test-{name}-{v}"),
                    version_number: (*v).into(),
                    dependencies: deps.iter().map(|d| (*d).into()).collect(),
                    is_active: true,
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        }
    }
    #[test]
    fn closure_raises_shared_minimum_and_handles_cycle() {
        let dir = tempfile::tempdir().unwrap();
        let a = package("A", &[("1.0.0", &["Test-B-1.0.0", "Test-C-1.0.0"])]);
        let b = package("B", &[("1.0.0", &[]), ("2.0.0", &["Test-A-1.0.0"])]);
        let c = package("C", &[("1.0.0", &["Test-B-2.0.0"])]);
        let plan = plan_install(&a, "1.0.0", &[a.clone(), b, c], dir.path()).unwrap();
        assert_eq!(plan.packages.len(), 3);
        assert_eq!(
            plan.packages
                .iter()
                .find(|p| p.package.full_name == "Test-B")
                .unwrap()
                .version
                .version_number,
            "2.0.0"
        );
    }
    #[test]
    fn pinned_root_conflict_fails() {
        let dir = tempfile::tempdir().unwrap();
        let a = package("A", &[("1.0.0", &["Test-B-1.0.0"])]);
        let b = package("B", &[("1.0.0", &["Test-A-2.0.0"])]);
        assert!(plan_install(&a, "1.0.0", &[a.clone(), b], dir.path()).is_err());
    }
    #[test]
    fn provided_runtime_does_not_pull_windows_distribution_extras() {
        let dir = tempfile::tempdir().unwrap();
        let a = package("A", &[("1.0.0", &["bbepis-BepInExPack-5.4.1905"])]);
        let mut runtime = package(
            "Runtime",
            &[("5.4.2122", &["Windows-DistributionExtra-1.0.0"])],
        );
        runtime.full_name = PROVIDED_RUNTIME.into();
        let plan = plan_install(&a, "1.0.0", &[a.clone(), runtime], dir.path()).unwrap();
        assert_eq!(plan.packages.len(), 2);
    }

    #[test]
    fn newer_r2api_core_reuses_the_adapted_platform_provider() {
        let dir = tempfile::tempdir().unwrap();
        let mut core = package("R2API_Core", &[("5.3.0", &[]), ("5.4.0", &[])]);
        core.full_name = compat::CORE.into();
        let mut pack = package("RoR2BepInExPack", &[("1.50.0", &[]), ("1.51.0", &[])]);
        pack.full_name = compat::PACK.into();
        let catalog = [core.clone(), pack.clone()];
        let plan = plan_install(&core, "5.4.0", &catalog, dir.path()).unwrap();
        assert_eq!(
            plan.packages.iter().map(|p| (p.package.full_name.as_str(), p.version.version_number.as_str()))
                .collect::<BTreeMap<_, _>>(),
            BTreeMap::from([(compat::CORE, "5.4.0"), (compat::PACK, "1.50.0")]),
        );
        assert!(plan_install(&pack, "1.51.0", &catalog, dir.path()).is_err());
    }

    #[test]
    fn starstorm_151_update_upgrades_an_installed_shared_utils() {
        let dir = tempfile::tempdir().unwrap();
        let mut starstorm = package(
            "Starstorm2",
            &[("0.6.48", &["TeamMoonstorm-MoonstormSharedUtils-2.5.1"])],
        );
        starstorm.full_name = compat::STARSTORM.into();
        let mut shared_utils = package("MoonstormSharedUtils", &[("2.5.1", &[]), ("2.6.3", &[])]);
        shared_utils.full_name = compat::STARSTORM_MSU.into();
        let previous = ProfileState {
            installed: vec![InstalledMod {
                full_name: compat::STARSTORM_MSU.into(),
                version: "2.5.1".into(),
                enabled: true,
                ..Default::default()
            }],
            ..Default::default()
        };
        previous.save(dir.path()).unwrap();

        let catalog = [starstorm.clone(), shared_utils];
        let plan = plan_install(&starstorm, "0.6.48", &catalog, dir.path()).unwrap();
        assert_eq!(
            plan.packages
                .iter()
                .find(|item| item.package.full_name == compat::STARSTORM_MSU)
                .unwrap()
                .version
                .version_number,
            "2.6.3"
        );
    }

    #[test]
    fn starstorm_151_repairs_the_dependency_in_an_existing_profile() {
        let dir = tempfile::tempdir().unwrap();
        let profile = ProfileState {
            installed: vec![
                InstalledMod {
                    full_name: compat::STARSTORM.into(),
                    version: "0.6.48".into(),
                    enabled: true,
                    dependencies: vec!["TeamMoonstorm-MoonstormSharedUtils-2.5.1".into()],
                    ..Default::default()
                },
                InstalledMod {
                    full_name: compat::STARSTORM_MSU.into(),
                    version: "2.6.3".into(),
                    enabled: true,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        profile.save(dir.path()).unwrap();

        let profile = prepare_compatibility(dir.path(), dir.path(), |_| {})
            .unwrap()
            .unwrap();
        assert!(
            profile
                .installed
                .iter()
                .find(|mod_info| mod_info.full_name == compat::STARSTORM)
                .unwrap()
                .dependencies
                .iter()
                .any(|dependency| dependency == compat::STARSTORM_MSU_DEPENDENCY)
        );
        assert!(
            prepare_compatibility(dir.path(), dir.path(), |_| {})
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn quality_installs_miscfixes_and_repairs_existing_profiles() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        let mut quality = package("Quality", &[("0.8.8", &[]), ("0.8.7", &[]), ("0.8.6", &[])]);
        quality.full_name = compat::QUALITY.into();
        let mut miscfixes = package("MiscFixes", &[("1.6.2", &[])]);
        miscfixes.full_name = "score-MiscFixes".into();
        let catalog = [quality.clone(), miscfixes];
        assert_eq!(plan_install(&quality, "0.8.6", &catalog, path).unwrap().packages.len(), 1);
        for version in ["0.8.7", "0.8.8"] {
            let plan = plan_install(&quality, version, &catalog, path).unwrap();
            assert!(plan.packages.iter().any(|entry| entry.package.full_name == "score-MiscFixes"));
        }

        let previous = ProfileState {
            installed: vec![InstalledMod {
                full_name: compat::QUALITY.into(),
                version: "0.8.8".into(),
                enabled: true,
                explicit: true,
                ..Default::default()
            }],
            ..Default::default()
        };
        previous.save(path).unwrap();
        fs::write(path.join("riskofrain2-catalog.json"), serde_json::to_vec(&catalog).unwrap()).unwrap();
        for release in ["Test-Quality-0.8.8", "Test-MiscFixes-1.6.2"] {
            let ready = path.join("packages").join(release);
            fs::create_dir_all(&ready).unwrap();
            fs::write(ready.join(".r2mml-complete"), release).unwrap();
        }
        let mut repaired = prepare_compatibility(path, path, |_| {}).unwrap().unwrap();
        let quality = repaired.installed.iter().find(|mod_info| mod_info.full_name == compat::QUALITY).unwrap();
        assert!(quality.explicit && quality.enabled);
        assert_eq!(quality.dependencies, [compat::QUALITY_DEPENDENCY]);
        let miscfixes = repaired.installed.iter().find(|mod_info| mod_info.full_name == "score-MiscFixes").unwrap();
        assert!(miscfixes.enabled && !miscfixes.explicit);
        assert!(prepare_compatibility(path, path, |_| {}).unwrap().is_none());

        repaired.installed.retain(|mod_info| mod_info.full_name != "score-MiscFixes");
        repaired.save(path).unwrap();
        let repaired = prepare_compatibility(path, path, |_| {}).unwrap().unwrap();
        assert!(repaired.installed.iter().any(|mod_info| {
            mod_info.full_name == "score-MiscFixes" && mod_info.version == "1.6.2" && mod_info.enabled
        }));
    }

    #[test]
    fn update_offers_use_newer_compatible_versions() {
        let mut items = package("Items", &[("2.9.9", &[]), ("2.10.0", &[]), ("3.0.0", &[])]);
        items.versions[2].is_active = false;
        let mut compatibility_pack = package("Pack", &[("1.50.0", &[]), ("1.50.1", &[])]);
        compatibility_pack.full_name = compat::PACK.into();
        let mut runtime = package("Runtime", &[("5.4.2122", &[])]);
        runtime.full_name = PROVIDED_RUNTIME.into();
        let state = ProfileState {
            installed: [
                ("Test-Items", "2.9.0"),
                (compat::PACK, "1.50.0"),
                (PROVIDED_RUNTIME, "5.4.2121"),
            ].map(|(full_name, version)| InstalledMod {
                full_name: full_name.into(),
                version: version.into(),
                ..Default::default()
            }).into(),
            ..Default::default()
        };
        let updates = mod_updates(&state, &[items, compatibility_pack, runtime]);
        assert_eq!(updates.len(), 1);
        assert_eq!(updates[0].versions, ["2.10.0", "2.9.9"]);
        assert_eq!(updates[0].installed_version, "2.9.0");
    }

    #[test]
    fn bulk_updates_are_one_transaction_and_preserve_switches() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        let a = package("A", &[("2.0.0", &[])]);
        let b = package("B", &[("2.0.0", &["Test-C-1.0.0"]), ("3.0.0", &["Test-A-3.0.0"])]);
        let c = package("C", &[("1.0.0", &[])]);
        let state = ProfileState {
            installed: vec![
                InstalledMod {
                    full_name: "Test-A".into(),
                    version: "1.0.0".into(),
                    enabled: false,
                    explicit: true,
                    ..Default::default()
                },
                InstalledMod {
                    full_name: "Test-B".into(),
                    version: "1.0.0".into(),
                    enabled: true,
                    explicit: true,
                    ..Default::default()
                },
                InstalledMod {
                    full_name: "Test-Unrelated".into(),
                    version: "1.0.0".into(),
                    enabled: true,
                    dependencies: vec!["Test-Unlisted-1.0.0".into()],
                    ..Default::default()
                },
                InstalledMod {
                    full_name: "Test-Unlisted".into(),
                    version: "1.0.0".into(),
                    enabled: true,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        state.save(path).unwrap();
        let original = fs::read(path.join("profile.json")).unwrap();
        let catalog = [a, b, c];
        let conflicting = [("Test-A".into(), "2.0.0".into()), ("Test-B".into(), "3.0.0".into())];
        assert!(update_mods(&conflicting, &catalog, path, path, |_| {}).is_err());
        assert_eq!(fs::read(path.join("profile.json")).unwrap(), original);
        for release in ["Test-A-2.0.0", "Test-B-2.0.0", "Test-C-1.0.0"] {
            let ready = path.join("packages").join(release);
            fs::create_dir_all(&ready).unwrap();
            fs::write(ready.join(".r2mml-complete"), release).unwrap();
        }
        let selected = [("Test-A".into(), "2.0.0".into()), ("Test-B".into(), "2.0.0".into())];
        let after = update_mods(&selected, &catalog, path, path, |_| {}).unwrap();
        let result: BTreeMap<_, _> = after.installed.iter()
            .map(|p| (p.full_name.as_str(), (p.version.as_str(), p.enabled, p.explicit)))
            .collect();
        assert_eq!(result["Test-A"], ("2.0.0", false, true));
        assert_eq!(result["Test-B"], ("2.0.0", true, true));
        assert_eq!(result["Test-C"], ("1.0.0", true, false));
        assert_eq!(result["Test-Unlisted"], ("1.0.0", true, false));
    }

    #[test]
    fn excludes_apple_double_metadata_without_hiding_regular_files() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("._Assembly.dll"), [0, 5, 22, 7]).unwrap();
        fs::write(dir.path().join("._payload"), b"ordinary file").unwrap();
        let mut files = Vec::new();
        list_files(dir.path(), dir.path(), &mut files).unwrap();
        assert_eq!(files, vec![PathBuf::from("._payload")]);
    }
    #[test]
    fn extraction_does_not_escape_destination() {
        let dir = tempfile::tempdir().unwrap();
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        writer
            .start_file("../escaped.txt", zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(b"forbidden").unwrap();
        let bytes = writer.finish().unwrap().into_inner();
        let output = dir.path().join("package");
        fs::create_dir(&output).unwrap();
        assert!(extract_archive(&bytes, &output).is_err());
        assert!(!dir.path().join("escaped.txt").exists());
    }
    #[test]
    fn rejects_traversal_on_both_platforms() {
        for path in [
            "../escape",
            "a/../../escape",
            "a\\..\\escape",
            "/absolute",
            "C:\\absolute",
            "a//b",
        ] {
            assert!(safe_member(path).is_err(), "{path}");
        }
        assert_eq!(
            safe_member("plugins/Mod/file.dll").unwrap(),
            PathBuf::from("plugins/Mod/file.dll")
        );
    }
    #[test]
    fn cannot_disable_a_required_mod() {
        let dir = tempfile::tempdir().unwrap();
        let state = ProfileState {
            installed: vec![
                InstalledMod {
                    full_name: "Test-A".into(),
                    version: "1.0.0".into(),
                    enabled: true,
                    dependencies: vec!["Test-B-1.0.0".into()],
                    ..Default::default()
                },
                InstalledMod {
                    full_name: "Test-B".into(),
                    version: "1.0.0".into(),
                    enabled: true,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        state.save(dir.path()).unwrap();
        let before = fs::read(dir.path().join("profile.json")).unwrap();
        assert!(!String::from_utf8_lossy(&before).contains("disabled_dependency_overrides"));
        assert!(ProfileState::load(dir.path()).unwrap().disabled_dependency_overrides.is_empty());
        assert!(toggle(dir.path(), "Test-B", false).is_err());
        assert!(remove(dir.path(), "Test-B").is_err());
        assert_eq!(before, fs::read(dir.path().join("profile.json")).unwrap());
    }

    fn installed(name: &str, enabled: bool, dependencies: &[&str]) -> InstalledMod {
        InstalledMod {
            full_name: format!("Test-{name}"),
            name: name.into(),
            owner: "Test".into(),
            version: "1.0.0".into(),
            enabled,
            dependencies: dependencies.iter().map(|s| (*s).to_owned()).collect(),
            ..Default::default()
        }
    }

    fn stage_test_package(profile: &Path, name: &str) {
        let directory = profile.join("packages").join(format!("Test-{name}-1.0.0"));
        fs::create_dir_all(directory.join("plugins")).unwrap();
        fs::write(directory.join(".r2mml-complete"), b"complete").unwrap();
        fs::write(directory.join("plugins/payload.txt"), name.as_bytes()).unwrap();
    }

    #[test]
    fn enabling_restores_transitive_dependencies_and_preserves_unrelated_choices() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = ProfileState {
            installed: vec![
                installed("A", false, &["Test-B-1.0.0", "Test-Shared-1.0.0"]),
                // Already enabled dependencies must also be traversed: their
                // own dependencies may have been explicitly disabled.
                installed("B", true, &["Test-C-1.0.0"]),
                installed("C", false, &["Test-A-1.0.0", "Test-Shared-1.0.0"]),
                installed("Shared", false, &[]),
                installed("OtherDependent", false, &["Test-A-1.0.0"]),
                installed("Unrelated", false, &[]),
                installed("UnrelatedConsumer", true, &["Test-Unrelated-1.0.0"]),
            ],
            disabled_dependency_overrides: BTreeSet::from([
                "Test-A".into(), "Test-C".into(), "Test-Unrelated".into(),
            ]),
        };
        state.installed[0].explicit = true;
        state.installed[5].explicit = true;
        state.save(dir.path()).unwrap();

        let updated = toggle(dir.path(), "Test-A", true).unwrap();
        // The cycle and shared dependency terminate without enabling reverse
        // dependents or changing install metadata / explicit-install flags.
        for package in &mut state.installed[..4] {
            package.enabled = true;
        }
        state.disabled_dependency_overrides = BTreeSet::from(["Test-Unrelated".into()]);
        let expected = serde_json::to_value(state).unwrap();
        assert_eq!(serde_json::to_value(updated).unwrap(), expected);
        assert_eq!(serde_json::to_value(ProfileState::load(dir.path()).unwrap()).unwrap(), expected);
    }

    #[test]
    fn enabling_missing_or_incompatible_dependencies_leaves_profile_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        for include_old_dependency in [false, true] {
            let mut state = ProfileState {
                installed: vec![
                    installed("A", false, &["Test-B-1.0.0"]),
                    installed("B", false, &["Test-C-2.0.0"]),
                ],
                disabled_dependency_overrides: BTreeSet::from(["Test-B".into()]),
            };
            if include_old_dependency {
                state.installed.push(installed("C", false, &[]));
                state.disabled_dependency_overrides.insert("Test-C".into());
            }
            state.save(dir.path()).unwrap();
            let before = fs::read(dir.path().join("profile.json")).unwrap();
            assert!(toggle(dir.path(), "Test-A", true).is_err());
            assert_eq!(fs::read(dir.path().join("profile.json")).unwrap(), before);
        }
    }

    #[test]
    fn disabling_plan_includes_transitive_dependents_once_and_ignores_disabled_mods() {
        let state = ProfileState {
            installed: vec![
                installed("A", true, &["Test-B-1.0.0"]),
                installed("B", true, &["Test-C-1.0.0"]),
                installed("C", true, &["Test-A-1.0.0"]),
                installed("D", true, &["Test-B-1.0.0", "Test-C-1.0.0"]),
                installed("E", false, &["Test-C-1.0.0"]),
                installed("Unrelated", true, &[]),
            ],
            ..Default::default()
        };
        assert_eq!(disable_plan(&state, "Test-C").unwrap(), ["Test-C", "Test-A", "Test-B", "Test-D"]);
        assert!(disable_plan(&state, "Test-Missing").is_err());
    }

    #[test]
    fn disable_all_changes_only_enabled_reverse_dependencies() {
        let dir = tempfile::tempdir().unwrap();
        let state = ProfileState {
            installed: vec![
                installed("A", true, &["Test-B-1.0.0"]),
                installed("B", true, &["Test-C-1.0.0"]),
                installed("C", true, &[]),
                installed("PreviouslyDisabled", false, &["Test-C-1.0.0"]),
                installed("Unrelated", true, &[]),
            ],
            ..Default::default()
        };
        state.save(dir.path()).unwrap();
        let updated = disable(dir.path(), "Test-C", DisableMode::AllDependents).unwrap();
        assert_eq!(updated.installed.iter().filter(|p| p.enabled).map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Unrelated"]);
        assert!(updated.disabled_dependency_overrides.is_empty());
        assert_eq!(serde_json::to_value(updated).unwrap(), serde_json::to_value(ProfileState::load(dir.path()).unwrap()).unwrap());
    }

    #[test]
    fn disable_only_survives_restart_and_materializes_dependents_without_disabled_package() {
        let dir = tempfile::tempdir().unwrap();
        let state = ProfileState {
            installed: vec![installed("A", true, &["Test-B-1.0.0"]), installed("B", true, &[])],
            ..Default::default()
        };
        state.save(dir.path()).unwrap();
        stage_test_package(dir.path(), "A");
        stage_test_package(dir.path(), "B");
        let active = materialize(dir.path()).unwrap();
        assert!(active.join("plugins/Test-B/payload.txt").is_file());
        disable(dir.path(), "Test-B", DisableMode::OnlySelected).unwrap();
        let restarted = ProfileState::load(dir.path()).unwrap();
        assert!(restarted.installed[0].enabled);
        assert!(!restarted.installed[1].enabled);
        assert!(restarted.disabled_dependency_overrides.contains("Test-B"));
        materialize(dir.path()).unwrap();
        assert!(active.join("plugins/Test-A/payload.txt").is_file());
        assert!(!active.join("plugins/Test-B").exists());
        toggle(dir.path(), "Test-A", false).unwrap();
        let reenabled = toggle(dir.path(), "Test-B", true).unwrap();
        assert!(reenabled.disabled_dependency_overrides.is_empty());
        toggle(dir.path(), "Test-A", true).unwrap();
    }

    #[test]
    fn disable_all_clears_prior_only_selected_override() {
        let dir = tempfile::tempdir().unwrap();
        let state = ProfileState {
            installed: vec![installed("A", true, &["Test-B-1.0.0"]), installed("B", true, &[])],
            ..Default::default()
        };
        state.save(dir.path()).unwrap();
        disable(dir.path(), "Test-B", DisableMode::OnlySelected).unwrap();
        let updated = disable(dir.path(), "Test-B", DisableMode::AllDependents).unwrap();
        assert!(updated.installed.iter().all(|p| !p.enabled));
        assert!(updated.disabled_dependency_overrides.is_empty());
    }

    #[test]
    fn disable_only_never_ignores_version_or_missing_dependency_errors() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = ProfileState {
            installed: vec![installed("A", true, &["Test-B-2.0.0"]), installed("B", true, &[]), installed("Unrelated", true, &[])],
            ..Default::default()
        };
        state.save(dir.path()).unwrap();
        let before = fs::read(dir.path().join("profile.json")).unwrap();
        assert!(disable(dir.path(), "Test-B", DisableMode::OnlySelected).is_err());
        assert_eq!(before, fs::read(dir.path().join("profile.json")).unwrap());
        state.installed.retain(|p| p.full_name != "Test-B");
        state.save(dir.path()).unwrap();
        let before = fs::read(dir.path().join("profile.json")).unwrap();
        assert!(disable(dir.path(), "Test-Unrelated", DisableMode::OnlySelected).is_err());
        assert_eq!(before, fs::read(dir.path().join("profile.json")).unwrap());
    }

    #[test]
    fn unrelated_install_does_not_reenable_explicitly_disabled_dependency() {
        let dir = tempfile::tempdir().unwrap();
        let state = ProfileState {
            installed: vec![installed("A", true, &["Test-B-1.0.0"]), installed("B", true, &[])],
            ..Default::default()
        };
        state.save(dir.path()).unwrap();
        disable(dir.path(), "Test-B", DisableMode::OnlySelected).unwrap();
        let c = package("C", &[("1.0.0", &[])]);
        let b = package("B", &[("1.0.0", &[])]);
        let plan = plan_install(&c, "1.0.0", &[c.clone(), b.clone()], dir.path()).unwrap();
        assert_eq!(plan.packages.len(), 1);
        stage_test_package(dir.path(), "C");
        let updated = install(&c, "1.0.0", &[c.clone(), b.clone()], dir.path(), &dir.path().join("cache"), |_| {}).unwrap();
        assert!(updated.disabled_dependency_overrides.contains("Test-B"));
        assert!(!updated.installed.iter().find(|p| p.full_name == "Test-B").unwrap().enabled);
        // Explicitly reinstalling the overridden dependency cannot bypass an
        // enabled mod's minimum version, and failure leaves the profile intact.
        let downgrade = package("B", &[("0.5.0", &[])]);
        let old_files = dir.path().join("packages/Test-B-0.5.0");
        fs::create_dir_all(&old_files).unwrap();
        fs::write(old_files.join(".r2mml-complete"), b"complete").unwrap();
        let before = fs::read(dir.path().join("profile.json")).unwrap();
        assert!(install(&downgrade, "0.5.0", &[downgrade.clone()], dir.path(), &dir.path().join("cache"), |_| {}).is_err());
        assert_eq!(before, fs::read(dir.path().join("profile.json")).unwrap());
        stage_test_package(dir.path(), "B");
        let reinstalled = install(&b, "1.0.0", &[b.clone()], dir.path(), &dir.path().join("cache"), |_| {}).unwrap();
        assert!(reinstalled.disabled_dependency_overrides.is_empty());
        assert!(reinstalled.installed.iter().find(|p| p.full_name == "Test-B").unwrap().enabled);
    }
}
