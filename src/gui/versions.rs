//! Versions tab state — selection, targets and command gating (Task 5);
//! rendering lands in Task 6.

use super::worker::{VersionsCmd, VersionsEvent};
use crate::process::ServerState;
use crate::versions::{Build, Target, VersionGroup};

/// Everything the Versions tab needs to render and to decide which single
/// primary command (install/stage) is available right now.
#[derive(Debug, Clone, Default)]
pub struct VersionsState {
    /// Fill project to browse (`supervisor.toml` `paper_project`).
    pub project: String,
    /// Version groups, newest first (sidebar).
    pub groups: Vec<VersionGroup>,
    pub selected_mc: Option<String>,
    pub selected_build: Option<u64>,
    pub builds: Vec<Build>,
    /// MC version `builds` belongs to.
    pub builds_for: Option<String>,
    /// MC version a `FetchBuilds` was already sent for (request-once guard).
    builds_requested_for: Option<String>,
    /// `initial_commands` has already fired.
    requested: bool,
    /// Live targets, kept fresh by `RefreshTargets` and the job events.
    pub installed: Option<Target>,
    pub staged: Option<Target>,
    /// Show ALPHA/BETA and `-pre`/`-rc` builds.
    pub show_experimental: bool,
    /// A download job is running.
    pub busy: bool,
    /// (downloaded bytes, total bytes).
    pub progress: (u64, Option<u64>),
    /// The cross-format world-change checkbox.
    pub acknowledge_world_change: bool,
    /// Last job error (until the next attempt).
    pub error: Option<String>,
}

/// The tab's one-time startup commands: refresh targets and the version list.
impl VersionsState {
    pub fn initial_commands(&mut self) -> Vec<VersionsCmd> {
        if self.requested {
            return Vec::new();
        }
        self.requested = true;
        vec![VersionsCmd::RefreshTargets, VersionsCmd::FetchVersions]
    }

    /// Ask the worker for the selected version's builds — once per selection
    /// (`select_mc` clears the guard, as does a successful response).
    pub fn take_build_request(&mut self) -> Option<VersionsCmd> {
        let mc = self.selected_mc.clone()?;
        if self.builds_for.as_deref() == Some(mc.as_str())
            || self.builds_requested_for.as_deref() == Some(mc.as_str())
        {
            return None;
        }
        self.builds_requested_for = Some(mc.clone());
        Some(VersionsCmd::FetchBuilds { mc })
    }

    /// Change the selected Minecraft version; the build list belongs to it.
    pub fn select_mc(&mut self, mc: String) {
        self.selected_mc = Some(mc);
        self.selected_build = None;
        self.builds.clear();
        self.builds_for = None;
        self.builds_requested_for = None;
        self.acknowledge_world_change = false;
    }

    /// The selected build as an installable target.
    pub fn selected_target(&self) -> Option<Target> {
        let mc = self.selected_mc.clone()?;
        let build_id = self.selected_build?;
        let build = self.builds.iter().find(|b| b.id == build_id)?;
        Some(Target {
            project: if self.project.is_empty() {
                "paper".into()
            } else {
                self.project.clone()
            },
            mc,
            build: build.id,
            channel: build.channel,
            sha256: build.sha256.clone(),
        })
    }

    /// Cross-format safety: acknowledge whenever the current jar is unknown
    /// or the target is a different Minecraft version.
    pub fn requires_ack(&self) -> bool {
        requires_ack(
            self.installed.as_ref(),
            self.selected_mc.as_deref().unwrap_or(""),
        )
    }

    /// The single primary button's command, or `None` when it must be
    /// disabled (busy, no target, already current/staged, unacked change).
    pub fn primary_command(&self, state: ServerState) -> Option<VersionsCmd> {
        if self.busy || self.requires_ack() && !self.acknowledge_world_change {
            return None;
        }
        let target = self.selected_target()?;
        if let Some(installed) = &self.installed {
            if installed.mc == target.mc && installed.build == target.build && target.build > 0 {
                return None;
            }
        }
        if let Some(staged) = &self.staged {
            if staged.mc == target.mc && staged.build == target.build {
                return None;
            }
        }
        let acknowledge_world_change = self.requires_ack() && self.acknowledge_world_change;
        Some(match state {
            ServerState::Offline => VersionsCmd::Install {
                target,
                acknowledge_world_change,
            },
            // Starting/Online/Paused/Draining: stage for the next start.
            _ => VersionsCmd::Stage {
                target,
                acknowledge_world_change,
            },
        })
    }

    /// Fold a worker event into the tab state.
    pub fn on_event(&mut self, ev: VersionsEvent) {
        match ev {
            VersionsEvent::Versions(groups) => {
                if self.selected_mc.is_none() {
                    let installed_mc = self.installed.as_ref().map(|t| t.mc.clone());
                    let pick = installed_mc
                        .filter(|mc| groups.iter().any(|g| g.versions.contains(mc)))
                        .or_else(|| groups.first().and_then(|g| g.versions.first().cloned()));
                    if let Some(mc) = pick {
                        self.selected_mc = Some(mc);
                    }
                }
                self.groups = groups;
            }
            VersionsEvent::Builds { mc, builds } => {
                // Stale responses for a deselected version are dropped; only
                // the answer to the outstanding request is stored.
                if self.builds_requested_for.as_deref() == Some(mc.as_str()) {
                    self.builds_for = Some(mc);
                    self.builds = builds;
                    self.builds_requested_for = None;
                }
            }
            VersionsEvent::Targets { installed, staged } => {
                if installed.is_some() {
                    self.installed = installed;
                    if let Some(t) = &self.installed {
                        if self.selected_mc.is_none() {
                            self.selected_mc = Some(t.mc.clone());
                        }
                    }
                }
                self.staged = staged;
            }
            VersionsEvent::Started { target: _ } => {
                self.busy = true;
                self.error = None;
                self.progress = (0, None);
            }
            VersionsEvent::Progress { downloaded, total } => {
                self.progress = (downloaded, total);
            }
            VersionsEvent::Staged { target } => {
                self.busy = false;
                self.progress = (0, None);
                self.staged = Some(target);
                self.error = None;
            }
            VersionsEvent::Installed {
                target,
                world_change: _,
                backup: _,
            } => {
                self.busy = false;
                self.progress = (0, None);
                self.installed = Some(target);
                self.staged = None;
                self.error = None;
            }
            VersionsEvent::Cancelled => {
                self.busy = false;
                self.progress = (0, None);
                self.staged = None;
                self.error = None;
            }
            VersionsEvent::Failed(msg) => {
                self.busy = false;
                self.progress = (0, None);
                self.error = Some(msg);
            }
        }
    }
}

/// World-format gate shared with the engine: an unknown current jar or a
/// different Minecraft version both demand an explicit acknowledgement.
pub fn requires_ack(installed: Option<&Target>, mc: &str) -> bool {
    match installed {
        None => true,
        Some(installed) => installed.mc != mc,
    }
}

/// Builds the tab shows: everything, or stable-only (spec: experimental
/// builds — ALPHA/BETA and `-pre`/`-rc` versions — stay behind the toggle;
/// version-level filtering uses [`crate::versions::is_experimental_version`]).
pub fn visible_builds(builds: &[Build], show_experimental: bool) -> Vec<&Build> {
    if show_experimental {
        builds.iter().collect()
    } else {
        builds.iter().filter(|b| b.channel.is_stable()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::versions::{Channel, WorldChange};

    fn target(mc: &str, build: u64) -> Target {
        Target {
            project: "paper".into(),
            mc: mc.into(),
            build,
            channel: Channel::Stable,
            sha256: "aa".into(),
        }
    }

    fn selecting(mc: &str, build: u64) -> VersionsState {
        VersionsState {
            selected_mc: Some(mc.into()),
            selected_build: Some(build),
            builds: vec![Build {
                id: build,
                channel: Channel::Stable,
                published: String::new(),
                sha256: "aa".into(),
                size: 1,
                url: String::new(),
            }],
            ..VersionsState::default()
        }
    }

    #[test]
    fn ack_is_required_without_an_installed_target_or_across_mc_versions() {
        assert!(requires_ack(None, "1.21.11"));
        assert!(requires_ack(Some(&target("1.21.11", 132)), "26.4"));
        assert!(!requires_ack(Some(&target("1.21.11", 132)), "1.21.11"));
    }

    #[test]
    fn primary_command_is_install_offline_and_stage_when_running() {
        let mut state = selecting("1.21.11", 133);
        state.installed = Some(target("1.21.11", 132));
        assert!(matches!(
            state.primary_command(ServerState::Offline),
            Some(VersionsCmd::Install { .. })
        ));
        assert!(matches!(
            state.primary_command(ServerState::Online),
            Some(VersionsCmd::Stage { .. })
        ));
        assert!(matches!(
            state.primary_command(ServerState::Starting),
            Some(VersionsCmd::Stage { .. })
        ));
    }

    #[test]
    fn primary_command_is_disabled_for_the_current_build_and_until_acknowledged() {
        let mut state = selecting("1.21.11", 133);
        state.installed = Some(target("1.21.11", 133));
        assert!(state.primary_command(ServerState::Offline).is_none());
        state.installed = Some(target("1.21.11", 132));
        state.acknowledge_world_change = false;
        state.selected_mc = Some("26.4".into());
        assert!(state.primary_command(ServerState::Offline).is_none());
        state.acknowledge_world_change = true;
        assert!(state.primary_command(ServerState::Offline).is_some());
    }

    #[test]
    fn events_clear_busy_and_track_targets() {
        let mut state = VersionsState::default();
        state.on_event(VersionsEvent::Started {
            target: target("1.21.11", 133),
        });
        assert!(state.busy);
        state.on_event(VersionsEvent::Installed {
            target: target("1.21.11", 133),
            world_change: WorldChange::Same,
            backup: None,
        });
        assert!(!state.busy);
        assert_eq!(state.installed.as_ref().unwrap().build, 133);
        assert!(state.staged.is_none());
        state.on_event(VersionsEvent::Failed("boom".into()));
        assert_eq!(state.error.as_deref(), Some("boom"));
    }

    #[test]
    fn initial_commands_run_once_and_experimental_builds_are_hidden() {
        let mut state = VersionsState::default();
        assert_eq!(state.initial_commands().len(), 2);
        assert!(state.initial_commands().is_empty());
        state.selected_mc = Some("1.21.11".into());
        assert!(matches!(
            state.take_build_request(),
            Some(VersionsCmd::FetchBuilds { .. })
        ));
        assert!(
            state.take_build_request().is_none(),
            "asked once per selection"
        );
        let builds = vec![
            Build {
                id: 133,
                channel: Channel::Beta,
                ..build(133)
            },
            Build {
                id: 132,
                channel: Channel::Stable,
                ..build(132)
            },
        ];
        assert_eq!(visible_builds(&builds, false).len(), 1);
        assert_eq!(visible_builds(&builds, true).len(), 2);
    }

    fn build(id: u64) -> Build {
        Build {
            id,
            channel: Channel::Stable,
            published: String::new(),
            sha256: "aa".into(),
            size: 1,
            url: String::new(),
        }
    }
}
