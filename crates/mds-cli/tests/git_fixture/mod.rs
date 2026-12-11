use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

pub struct Repo {
    _dir: tempfile::TempDir,
    pub repo: PathBuf,
    pub home: PathBuf,
}

impl Repo {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        let home = dir.path().join("home");
        fs::create_dir(&repo).unwrap();
        fs::create_dir(&home).unwrap();
        let fixture = Self {
            _dir: dir,
            repo,
            home,
        };
        fixture.git(&["init", "--quiet"]);
        fixture.git(&["config", "user.name", "MDS Test"]);
        fixture.git(&["config", "user.email", "mds-test@example.invalid"]);
        fixture.git(&["config", "core.autocrlf", "false"]);
        fixture
    }

    pub fn git_env(&self, cmd: &mut Command) {
        for (key, _) in std::env::vars_os() {
            if key
                .as_encoded_bytes()
                .get(..4)
                .is_some_and(|p| p.eq_ignore_ascii_case(b"GIT_"))
            {
                cmd.env_remove(key);
            }
        }
        cmd.env("HOME", &self.home)
            .env("GIT_CONFIG_GLOBAL", self.home.join("gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_TERMINAL_PROMPT", "0");
    }

    pub fn git_at(&self, dir: &Path, args: &[&str]) -> Output {
        let mut cmd = Command::new("git");
        self.git_env(&mut cmd);
        cmd.current_dir(dir).args(args).output().unwrap()
    }

    pub fn git(&self, args: &[&str]) -> String {
        git_stdout(self.git_at(&self.repo, args))
    }

    pub fn two_commits(entry: &str) -> Self {
        let fixture = Self::new();
        fixture.write(entry, "one\n");
        fixture.commit("first");
        fixture.write(entry, "two\n");
        fixture.commit("second");
        fixture
    }

    pub fn write(&self, key: &str, text: impl AsRef<[u8]>) {
        let path = self.repo.join(key);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    pub fn commit(&self, tag: &str) {
        self.git(&["add", "--all"]);
        self.git(&["commit", "--quiet", "-m", tag]);
        self.git(&["tag", tag]);
    }
}

pub fn git_stdout(output: Output) -> String {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}
