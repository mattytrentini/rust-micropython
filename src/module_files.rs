use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
};

pub struct ModuleFile {
    pub path: PathBuf,
    pub package: bool,
}

pub fn discover(root: &Path) -> io::Result<BTreeMap<String, ModuleFile>> {
    let mut files = BTreeMap::new();
    discover_at(root, "", &mut files)?;
    Ok(files)
}

fn discover_at(
    dir: &Path,
    prefix: &str,
    files: &mut BTreeMap<String, ModuleFile>,
) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let path = entry.path();
        if kind.is_dir() {
            let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            let init = path.join("__init__.mpy");
            if name.contains('.') || !init.is_file() {
                continue;
            }
            let name = qualified(prefix, name);
            discover_at(&path, &name, files)?;
            // As in MicroPython, a package takes priority over a file of the same name.
            files.insert(
                name,
                ModuleFile {
                    path: init,
                    package: true,
                },
            );
        } else if kind.is_file() && path.extension().is_some_and(|extension| extension == "mpy") {
            let Some(name) = path.file_stem().and_then(|name| name.to_str()) else {
                continue;
            };
            if name != "__init__" && !name.contains('.') {
                files.entry(qualified(prefix, name)).or_insert(ModuleFile {
                    path,
                    package: false,
                });
            }
        }
    }
    Ok(())
}

fn qualified(prefix: &str, name: &str) -> String {
    if prefix.is_empty() {
        name.into()
    } else {
        format!("{prefix}.{name}")
    }
}
