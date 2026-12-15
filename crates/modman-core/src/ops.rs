//! Planning (dependencies, overlaps, restacking) and running batches of install/uninstall steps.

use anyhow::{Result, anyhow};
use std::collections::{HashMap, HashSet};

use crate::channel::{Channel, InstallStatus};
use crate::deploy;
use crate::progress::Progress;
use crate::util;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// Install a package; `bool` = pulled in as a dependency.
    Install(String, bool),
    Uninstall(String),
}

impl std::fmt::Display for Step {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Step::Install(id, false) => write!(f, "install {id}"),
            Step::Install(id, true) => write!(f, "install {id} (dependency)"),
            Step::Uninstall(id) => write!(f, "uninstall {id}"),
        }
    }
}

/// A batch of steps plus everything the user may want to be warned about first.
#[derive(Debug, Clone, Default)]
pub struct Plan {
    pub steps: Vec<Step>,
    /// Dependencies that will be installed in addition to the selection.
    pub extra_installs: Vec<String>,
    /// (package, missing dependency reference)
    pub missing_deps: Vec<(String, String)>,
    /// (package, mods whose files it will overwrite)
    pub overlaps: Vec<(String, Vec<String>)>,
    /// Mods that must be uninstalled in addition to the selection (they depend on it).
    pub extra_uninstalls: Vec<String>,
    /// Mods that sit on top of the selection and will be taken off and put back.
    pub restacked: Vec<String>,
    /// Unused automatic dependencies that will be removed.
    pub cleaned: Vec<String>,
}

impl Plan {
    pub fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }

    /// Human-readable warnings, honouring the channel's warning switches.
    pub fn warnings(&self, ch: &Channel) -> Vec<String> {
        let c = &ch.cfg;
        let mut w = Vec::new();
        if c.warn_missing_deps {
            for (p, d) in &self.missing_deps {
                w.push(format!("{p} needs {d}, which is not in the library."));
            }
        }
        if c.warn_extra_install && !self.extra_installs.is_empty() {
            w.push(format!("Dependencies will also be installed: {}", self.extra_installs.join(", ")));
        }
        if c.warn_overlaps {
            for (p, o) in &self.overlaps {
                w.push(format!("{p} overwrites files of: {}", o.join(", ")));
            }
        }
        if c.warn_extra_uninstall && !self.extra_uninstalls.is_empty() {
            w.push(format!("These depend on the selection and will also be uninstalled: {}", self.extra_uninstalls.join(", ")));
        }
        if c.warn_extra_uninstall && !self.restacked.is_empty() {
            let verb = if c.restack { "temporarily removed and re-installed" } else { "uninstalled" };
            w.push(format!("These overlap the selection and will be {verb}: {}", self.restacked.join(", ")));
        }
        if !self.cleaned.is_empty() {
            w.push(format!("Unused dependencies will be removed: {}", self.cleaned.join(", ")));
        }
        w
    }
}

/// Plan installing `ids` (library identities) with their dependencies, dependencies first.
pub fn plan_install(ch: &Channel, ids: &[String]) -> Plan {
    let mut plan = Plan::default();
    let mut order: Vec<(String, bool)> = Vec::new();
    let requested: HashSet<String> = ids.iter().map(|s| s.to_lowercase()).collect();
    let mut visiting = HashSet::new();

    fn visit(
        ch: &Channel,
        id: &str,
        as_dep: bool,
        order: &mut Vec<(String, bool)>,
        visiting: &mut HashSet<String>,
        plan: &mut Plan,
        requested: &HashSet<String>,
    ) {
        let low = id.to_lowercase();
        if ch.is_installed(id) || order.iter().any(|(o, _)| o.eq_ignore_ascii_case(id)) || !visiting.insert(low.clone()) {
            return;
        }
        let Some(pkg) = ch.package(id) else {
            return;
        };
        for dep in &pkg.dependencies {
            match ch.resolve_dep(dep) {
                Some(d) if !d.eq_ignore_ascii_case(id) => {
                    if !ch.is_installed(&d) && !requested.contains(&d.to_lowercase()) && !plan.extra_installs.contains(&d) {
                        plan.extra_installs.push(d.clone());
                    }
                    visit(ch, &d, !requested.contains(&d.to_lowercase()), order, visiting, plan, requested);
                }
                Some(_) => {}
                None => plan.missing_deps.push((pkg.identity.clone(), dep.clone())),
            }
        }
        order.push((pkg.identity.clone(), as_dep));
    }

    for id in ids {
        visit(ch, id, false, &mut order, &mut visiting, &mut plan, &requested);
    }

    // Overlaps, simulating the stack as it grows.
    let mut owners = ch.owners();
    for (id, _) in &order {
        if let Some(p) = ch.package(id) {
            let mut hit: Vec<String> = Vec::new();
            for e in &p.entries {
                let k = util::key(&e.rel);
                if let Some(o) = owners.get(&k) {
                    if !hit.contains(o) {
                        hit.push(o.clone());
                    }
                }
            }
            for e in &p.entries {
                owners.insert(util::key(&e.rel), p.identity.clone());
            }
            if !hit.is_empty() {
                plan.overlaps.push((id.clone(), hit));
            }
        }
    }
    plan.steps = order.into_iter().map(|(id, dep)| Step::Install(id, dep)).collect();
    plan
}

/// Plan uninstalling `ids`. Mods that depend on them are removed too. Mods installed later that
/// overwrite any of their files are taken off first and, if `restack` is on, put back afterwards,
/// so every file ends up exactly as if the selection had never been installed.
pub fn plan_uninstall(ch: &Channel, ids: &[String]) -> Plan {
    let mut plan = Plan::default();
    let installed = &ch.installed;
    let keys: HashMap<String, HashSet<String>> = installed.iter().map(|m| (m.identity.clone(), m.keys())).collect();
    let mut set: HashSet<String> = ids.iter().filter_map(|i| ch.manifest(i).map(|m| m.identity.clone())).collect();
    let mut dependents: HashSet<String> = HashSet::new();
    let mut restack: HashSet<String> = HashSet::new();

    loop {
        let mut changed = false;
        for m in installed {
            if set.contains(&m.identity) {
                continue;
            }
            // Depends on something being removed?
            let depends = m.dependencies.iter().any(|d| ch.resolve_dep(d).is_some_and(|r| set.contains(&r)));
            // Sits on top of something being removed and shares files with it?
            let covers = installed.iter().any(|s| set.contains(&s.identity) && s.order < m.order && !keys[&s.identity].is_disjoint(&keys[&m.identity]));
            if depends {
                dependents.insert(m.identity.clone());
                restack.remove(&m.identity);
                set.insert(m.identity.clone());
                changed = true;
            } else if covers {
                restack.insert(m.identity.clone());
                set.insert(m.identity.clone());
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    // Unused automatic dependencies.
    if ch.cfg.clean_unused_deps {
        loop {
            let mut changed = false;
            for m in installed {
                if set.contains(&m.identity) || !m.as_dependency {
                    continue;
                }
                let needed = installed
                    .iter()
                    .filter(|o| !set.contains(&o.identity) || restack.contains(&o.identity))
                    .any(|o| o.dependencies.iter().any(|d| ch.resolve_dep(d).is_some_and(|r| r == m.identity)));
                if !needed {
                    plan.cleaned.push(m.identity.clone());
                    set.insert(m.identity.clone());
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
    }

    let mut removal: Vec<&crate::channel::InstallManifest> = installed.iter().filter(|m| set.contains(&m.identity)).collect();
    removal.sort_by(|a, b| b.order.cmp(&a.order)); // top of the stack first
    plan.steps = removal.iter().map(|m| Step::Uninstall(m.identity.clone())).collect();
    plan.extra_uninstalls = dependents.into_iter().collect();
    plan.extra_uninstalls.sort();
    let mut re: Vec<&crate::channel::InstallManifest> = installed.iter().filter(|m| restack.contains(&m.identity)).collect();
    re.sort_by_key(|m| m.order);
    plan.restacked = re.iter().map(|m| m.identity.clone()).collect();
    if ch.cfg.restack {
        for m in re {
            if ch.package(&m.identity).is_some() {
                plan.steps.push(Step::Install(m.identity.clone(), m.as_dependency));
            }
        }
    }
    plan
}

/// Plan switching the channel to exactly the mods of a preset (plus their dependencies),
/// in the preset's order.
pub fn plan_preset(ch: &Channel, mods: &[String]) -> Plan {
    let want_install = plan_install(ch, mods);
    let mut wanted: HashSet<String> = mods.iter().map(|s| s.to_lowercase()).collect();
    for s in &want_install.steps {
        if let Step::Install(id, _) = s {
            wanted.insert(id.to_lowercase());
        }
    }
    // Keep installed dependencies of wanted mods.
    let mut frontier: Vec<String> = wanted.iter().cloned().collect();
    while let Some(id) = frontier.pop() {
        let deps: Vec<String> = ch
            .package(&id)
            .map(|p| p.dependencies.clone())
            .or_else(|| ch.manifest(&id).map(|m| m.dependencies.clone()))
            .unwrap_or_default();
        for d in deps {
            if let Some(r) = ch.resolve_dep(&d) {
                if wanted.insert(r.to_lowercase()) {
                    frontier.push(r.to_lowercase());
                }
            }
        }
    }
    let remove: Vec<String> = ch.installed.iter().filter(|m| !wanted.contains(&m.identity.to_lowercase())).map(|m| m.identity.clone()).collect();
    let mut plan = if remove.is_empty() { Plan::default() } else { plan_uninstall(ch, &remove) };
    // Re-installs of wanted mods from restacking are kept; unwanted ones dropped.
    plan.steps.retain(|s| match s {
        Step::Install(id, _) => wanted.contains(&id.to_lowercase()),
        Step::Uninstall(_) => true,
    });
    let reinstalled: HashSet<String> = plan
        .steps
        .iter()
        .filter_map(|s| if let Step::Install(id, _) = s { Some(id.to_lowercase()) } else { None })
        .collect();
    for s in want_install.steps {
        if let Step::Install(id, _) = &s {
            if reinstalled.contains(&id.to_lowercase()) {
                continue;
            }
        }
        plan.steps.push(s);
    }
    plan.extra_installs = want_install.extra_installs;
    plan.missing_deps = want_install.missing_deps;
    plan.overlaps = want_install.overlaps;
    plan
}

/// Summary of an executed plan.
#[derive(Debug, Default)]
pub struct RunReport {
    pub done: Vec<Step>,
    pub failed: Option<(Step, String)>,
    pub kept_changed: Vec<String>,
}

/// Run the steps in order. Stops at the first failure (that step is rolled back; earlier steps
/// stay applied, which is always a consistent state). Reloads install state as it goes.
pub fn execute(ch: &mut Channel, plan: &Plan, progress: &Progress) -> RunReport {
    let mut report = RunReport::default();
    for step in &plan.steps {
        if progress.is_cancelled() {
            report.failed = Some((step.clone(), "cancelled".into()));
            break;
        }
        let r: Result<()> = (|| match step {
            Step::Install(id, dep) => {
                let pkg = ch.package(id).cloned().ok_or_else(|| anyhow!("{id} is not in the library"))?;
                let order = ch.next_order();
                let m = deploy::install(ch, &pkg, order, *dep, progress)?;
                ch.installed.push(m);
                Ok(())
            }
            Step::Uninstall(id) => {
                let r = deploy::uninstall(ch, id, progress)?;
                report.kept_changed.extend(r.kept_changed);
                ch.installed.retain(|m| !m.identity.eq_ignore_ascii_case(id));
                Ok(())
            }
        })();
        match r {
            Ok(()) => report.done.push(step.clone()),
            Err(e) => {
                progress.log(format!("FAILED: {step}: {e:#}"));
                report.failed = Some((step.clone(), format!("{e:#}")));
                break;
            }
        }
    }
    let _ = ch.refresh_installed();
    report
}

/// Finish or roll back operations interrupted by a crash or power loss. Returns what was done.
pub fn recover(ch: &mut Channel, progress: &Progress) -> Result<Vec<String>> {
    let mut done = Vec::new();
    let pending: Vec<_> = ch.installed.iter().filter(|m| m.status != InstallStatus::Installed).cloned().collect();
    for m in pending {
        let store = ch.store_dir(&m.identity);
        let check = m.status == InstallStatus::Uninstalling;
        deploy::restore(&ch.cfg.target, &store, &m, check, progress)?;
        done.push(match m.status {
            InstallStatus::Installing => format!("Rolled back interrupted install of {}", m.identity),
            _ => format!("Completed interrupted uninstall of {}", m.identity),
        });
    }
    ch.refresh_installed()?;
    Ok(done)
}
