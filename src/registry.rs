use mime::Mime;
use std::path::Path;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Rank {
    None,
    Fallback,
    Preferred,
}

pub trait Viewer: Send + Sync {
    fn id(&self) -> &'static str;
    fn supports(&self, mime: &Mime, path: &Path) -> Rank;
}

pub struct Registry {
    viewers: Vec<Box<dyn Viewer>>,
}

impl Registry {
    pub fn new() -> Self {
        Self {
            viewers: Vec::new(),
        }
    }

    pub fn register(&mut self, viewer: Box<dyn Viewer>) {
        self.viewers.push(viewer);
    }

    pub fn select(&self, mime: &Mime, path: &Path) -> Option<(&'static str, Rank)> {
        let mut best: Option<(usize, Rank)> = None;
        for (i, viewer) in self.viewers.iter().enumerate() {
            let rank = viewer.supports(mime, path);
            if rank == Rank::None {
                continue;
            }
            match best {
                Some((_, best_rank)) if rank <= best_rank => {}
                _ => best = Some((i, rank)),
            }
        }
        best.map(|(i, rank)| (self.viewers[i].id(), rank))
    }
}

impl Default for Registry {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
struct FakeViewer {
    id: &'static str,
    rank: Rank,
}

#[cfg(test)]
impl Viewer for FakeViewer {
    fn id(&self) -> &'static str {
        self.id
    }
    fn supports(&self, mime: &Mime, path: &Path) -> Rank {
        let _ = (mime, path);
        self.rank
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reg(ranks: &[Rank]) -> Registry {
        let mut r = Registry::new();
        for (i, rank) in ranks.iter().enumerate() {
            r.register(Box::new(FakeViewer {
                id: Box::leak(format!("v{i}").into_boxed_str()),
                rank: *rank,
            }));
        }
        r
    }

    #[test]
    fn selects_highest_rank() {
        let r = reg(&[Rank::None, Rank::Preferred, Rank::Fallback]);
        let m: Mime = "text/plain".parse().unwrap();
        assert_eq!(r.select(&m, Path::new("/x")).unwrap().0, "v1");
    }

    #[test]
    fn tie_breaks_by_registration_order() {
        let r = reg(&[Rank::Fallback, Rank::Fallback]);
        let m: Mime = "text/plain".parse().unwrap();
        assert_eq!(r.select(&m, Path::new("/x")).unwrap().0, "v0");
    }

    #[test]
    fn none_when_unsupported() {
        let r = reg(&[Rank::None]);
        let m: Mime = "text/plain".parse().unwrap();
        assert!(r.select(&m, Path::new("/x")).is_none());
    }
}
