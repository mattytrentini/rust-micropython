mod module_files;

use std::{
    cell::OnceCell,
    collections::BTreeMap,
    env, fmt, fs, io,
    path::{Path, PathBuf},
    process::ExitCode,
};

use module_files::ModuleFile;
use mpy_run::{Error, ModuleImage, ModuleSource};

struct FileImage {
    file: ModuleFile,
    data: OnceCell<io::Result<Vec<u8>>>,
}

struct DirectorySource<'a> {
    root: &'a Path,
    files: OnceCell<io::Result<BTreeMap<String, FileImage>>>,
}

impl ModuleSource for DirectorySource<'_> {
    fn load(&self, name: &str) -> Result<Option<ModuleImage<'_>>, Error> {
        let files = self.files.get_or_init(|| {
            Ok(module_files::discover(self.root)?
                .into_iter()
                .map(|(name, file)| {
                    (
                        name,
                        FileImage {
                            file,
                            data: OnceCell::new(),
                        },
                    )
                })
                .collect())
        });
        let files = files
            .as_ref()
            .map_err(|_| Error::Runtime("cannot index .mpy directory"))?;
        let Some((name, image)) = files.get_key_value(name) else {
            return Ok(None);
        };
        let bytecode = image.data.get_or_init(|| fs::read(&image.file.path));
        let bytecode = bytecode
            .as_ref()
            .map_err(|_| Error::Runtime("cannot read .mpy image"))?;
        Ok(Some(ModuleImage {
            name,
            bytecode,
            package: image.file.package,
        }))
    }
}

struct Output(io::StdoutLock<'static>);

impl fmt::Write for Output {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        io::Write::write_all(&mut self.0, text.as_bytes()).map_err(|_| fmt::Error)
    }
}

fn main() -> ExitCode {
    let mut args = env::args_os().skip(1);
    let Some(path) = args.next().filter(|_| args.next().is_none()) else {
        eprintln!("usage: mpy-run FILE.mpy");
        return ExitCode::FAILURE;
    };
    let path = PathBuf::from(path);
    let data = match fs::read(&path) {
        Ok(data) => data,
        Err(err) => {
            eprintln!("{}: {err}", path.display());
            return ExitCode::FAILURE;
        }
    };
    let source = DirectorySource {
        root: path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or(Path::new(".")),
        files: OnceCell::new(),
    };
    match mpy_run::run_with_modules(&data, &source, &mut Output(io::stdout().lock())) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("{}: {err}", path.display());
            ExitCode::FAILURE
        }
    }
}
