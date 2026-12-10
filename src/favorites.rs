use std::{
    env, fs, io,
    path::{Path, PathBuf},
};

#[derive(Clone, PartialEq)]
pub struct Favorite {
    pub name: String,
    pub directory: PathBuf,
}

pub fn file() -> io::Result<PathBuf> {
    let directory =
        env::var_os("LOCALAPPDATA").ok_or_else(|| io::Error::other("找不到本机配置目录"))?;
    Ok(PathBuf::from(directory)
        .join("BashTab")
        .join("favorites.tsv"))
}

pub fn load(file: &Path) -> io::Result<Vec<Favorite>> {
    let data = match fs::read_to_string(file) {
        Ok(data) => data,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    data.lines()
        .map(|line| {
            let (name, directory) = line
                .split_once('\t')
                .ok_or_else(|| io::Error::other("收藏文件格式错误"))?;
            let directory = PathBuf::from(directory);
            if name.is_empty() || !directory.is_absolute() {
                return Err(io::Error::other("收藏文件格式错误"));
            }
            Ok(Favorite {
                name: name.to_owned(),
                directory,
            })
        })
        .collect()
}

pub fn save(file: &Path, entries: &[Favorite]) -> io::Result<()> {
    let mut data = String::new();
    for entry in entries {
        let path = entry
            .directory
            .to_str()
            .filter(|path| !path.contains(['\t', '\r', '\n']))
            .ok_or_else(|| io::Error::other("无法保存此目录的路径"))?;
        data.push_str(&entry.name);
        data.push('\t');
        data.push_str(path);
        data.push('\n');
    }
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent)?;
    }
    let temporary = file.with_extension("tmp");
    let mut output = fs::File::create(&temporary)?;
    use io::Write;
    output.write_all(data.as_bytes())?;
    output.sync_all()?;
    drop(output);
    fs::rename(temporary, file)
}
