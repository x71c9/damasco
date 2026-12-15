//! `damasco uninstall`: runs the uninstaller that the installer keeps next
//! to the binary, the `uninstall.sh` of the installed release. The script
//! asks before deleting anything, so it takes this process's place (exec):
//! the terminal, the question and Ctrl+C go straight to it, and the binary
//! it deletes is no longer running.

use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::Command;

/// Where the installer puts the uninstaller of its release.
pub const SCRIPT: &str = "/usr/local/lib/damasco/uninstall.sh";

/// The same script, for when the local copy is missing.
const FROM_THE_WEB: &str = "curl -fsSL https://get.damasco.dev/uninstall.sh | sudo bash";

/// Runs the uninstaller for every installation, or for the named one; only
/// returns when it could not start.
pub fn run(instance: Option<&str>, dry_run: bool, keep_data: bool) -> Result<(), String> {
    if crate::update::by_nix() {
        return Err(
            "installed with Nix: remove services.damasco from the system configuration and rebuild"
                .into(),
        );
    }
    if !Path::new(SCRIPT).is_file() {
        return Err(format!(
            "{SCRIPT} is missing (an installation older than 2.18.0); run: {FROM_THE_WEB}"
        ));
    }
    let err = command(Path::new(SCRIPT), instance, dry_run, keep_data).exec();
    Err(format!("running {SCRIPT}: {err}"))
}

fn command(script: &Path, instance: Option<&str>, dry_run: bool, keep_data: bool) -> Command {
    let mut command = Command::new("bash");
    command.arg(script);
    if dry_run {
        command.arg("--dry-run");
    }
    if keep_data {
        command.arg("--keep-data");
    }
    if let Some(name) = instance {
        command.env("DAMASCO_INSTANCE", name);
    }
    command
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    #[test]
    fn options_become_the_arguments_of_the_script() {
        let script = Path::new(SCRIPT);
        let plain = command(script, None, false, false);
        assert_eq!(plain.get_program(), "bash");
        assert_eq!(plain.get_args().collect::<Vec<_>>(), [OsStr::new(SCRIPT)]);
        assert_eq!(plain.get_envs().count(), 0);

        let all = command(script, Some("blog"), true, true);
        assert_eq!(
            all.get_args().collect::<Vec<_>>(),
            [SCRIPT, "--dry-run", "--keep-data"].map(OsStr::new)
        );
        assert_eq!(
            all.get_envs().collect::<Vec<_>>(),
            [(OsStr::new("DAMASCO_INSTANCE"), Some(OsStr::new("blog")))]
        );
    }
}
