//! Export the agent skill shipped with this binary.

use std::fs;
use std::io::{self, Write};
use std::path::Path;

use anyhow::{Context, Result, bail};
use tempfile::NamedTempFile;

macro_rules! skill_file {
    ($name:literal, $mode:literal) => {
        (
            $name,
            include_bytes!(concat!("../skills/tuicr/", $name)),
            $mode,
        )
    };
}

const FILES: &[(&str, &[u8], u32)] = &[
    skill_file!("SKILL.md", 0o644),
    skill_file!("_tuicr-common.sh", 0o644),
    skill_file!("tuicr-wrapper.sh", 0o755),
    skill_file!("tuicr-wrapper-cmux.sh", 0o755),
    skill_file!("tuicr-wrapper-herdr.sh", 0o755),
    skill_file!("tuicr-wrapper-rex.sh", 0o755),
    skill_file!("tuicr-wrapper-zellij.sh", 0o755),
];

pub(super) fn export(dir: &Path, force: bool) -> Result<()> {
    fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;

    // Check the entire bundle before writing, including dangling symlinks.
    for &(name, _, _) in FILES {
        let path = dir.join(name);
        match path.symlink_metadata() {
            Ok(meta) if !meta.is_file() => {
                bail!("refusing to replace non-regular file {}", path.display());
            }
            Ok(_) if !force => bail!("{} exists, use --force to replace it", path.display()),
            Ok(_) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => {
                return Err(err).with_context(|| format!("cannot inspect {}", path.display()));
            }
        }
    }

    for &(name, contents, _mode) in FILES {
        let path = dir.join(name);
        let mut temp = NamedTempFile::new_in(dir)
            .with_context(|| format!("cannot stage {}", path.display()))?;
        temp.write_all(contents)
            .with_context(|| format!("cannot write {}", path.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            temp.as_file()
                .set_permissions(fs::Permissions::from_mode(_mode))
                .with_context(|| format!("cannot set permissions on {}", path.display()))?;
        }
        if force {
            temp.persist(&path)
        } else {
            temp.persist_noclobber(&path)
        }
        .with_context(|| format!("cannot export {}", path.display()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn force_rejects_symlink_without_changing_target_or_earlier_files() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("local");
        let link = dir.path().join("tuicr-wrapper.sh");
        fs::write(&target, "keep").unwrap();
        std::os::unix::fs::symlink(&target, &link).unwrap();

        let err = export(dir.path(), true).unwrap_err();
        assert!(err.to_string().contains("tuicr-wrapper.sh"));
        assert_eq!(fs::read_link(link).unwrap(), target);
        assert_eq!(fs::read_to_string(target).unwrap(), "keep");
        assert!(!dir.path().join("SKILL.md").exists());
    }

    #[test]
    fn force_rejects_directory_before_replacing_any_files() {
        let dir = tempfile::tempdir().unwrap();
        let skill = dir.path().join("SKILL.md");
        fs::write(&skill, "edited").unwrap();
        fs::create_dir(dir.path().join("tuicr-wrapper.sh")).unwrap();

        let err = export(dir.path(), true).unwrap_err();
        assert!(err.to_string().contains("tuicr-wrapper.sh"));
        assert_eq!(fs::read_to_string(skill).unwrap(), "edited");
    }
}
