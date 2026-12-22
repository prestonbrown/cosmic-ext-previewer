use std::path::{Path, PathBuf};

pub fn siblings(path: &Path) -> Vec<PathBuf> {
    let Some(parent) = path.parent() else {
        return Vec::new();
    };
    let Ok(entries) = std::fs::read_dir(parent) else {
        return Vec::new();
    };
    let mut list: Vec<PathBuf> = entries
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .collect();
    list.sort();
    list
}

/// The file `offset` places from `current` in the sorted `siblings`. A file
/// that is gone from the folder still has its place in the order.
pub fn neighbor(current: &Path, siblings: &[PathBuf], offset: isize) -> Option<PathBuf> {
    let next = match siblings.binary_search_by(|p| p.as_path().cmp(current)) {
        Ok(at) => at as isize + offset,
        Err(at) if offset > 0 => at as isize + offset - 1,
        Err(at) => at as isize + offset,
    };
    if next < 0 || next as usize >= siblings.len() {
        return None;
    }
    Some(siblings[next as usize].clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of three files and a subfolder; returns it (deleted on
    /// drop) and the middle file.
    fn setup() -> (tempfile::TempDir, std::path::PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        std::fs::write(dir.join("a.txt"), "a").unwrap();
        std::fs::write(dir.join("b.txt"), "b").unwrap();
        std::fs::create_dir_all(dir.join("subdir")).unwrap(); // must be excluded
        std::fs::write(dir.join("c.txt"), "c").unwrap();
        let b = dir.join("b.txt");
        (tmp, b)
    }

    #[test]
    fn siblings_sorted_files_only() {
        let (_dir, b) = setup();
        let s = siblings(&b);
        let names: Vec<_> = s
            .iter()
            .map(|p| p.file_name().unwrap().to_str().unwrap())
            .collect();
        assert_eq!(names, vec!["a.txt", "b.txt", "c.txt"]);
    }

    #[test]
    fn neighbor_clamps() {
        let (_dir, b) = setup();
        let s = siblings(&b);
        assert!(neighbor(&s[0], &s, -1).is_none());
        assert_eq!(neighbor(&s[0], &s, 1), Some(s[1].clone()));
        assert!(neighbor(&s[2], &s, 1).is_none());
    }

    #[test]
    fn a_deleted_file_still_has_neighbors() {
        let (dir, b) = setup();
        std::fs::remove_file(&b).unwrap();
        let s = siblings(&b);
        assert_eq!(neighbor(&b, &s, 1), Some(dir.path().join("c.txt")));
        assert_eq!(neighbor(&b, &s, -1), Some(dir.path().join("a.txt")));
        assert_eq!(neighbor(&b, &s, 2), None);
        assert_eq!(neighbor(&b, &s, -2), None);
    }
}
