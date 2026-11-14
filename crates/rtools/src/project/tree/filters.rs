use std::path::Path;

use globset::{Glob, GlobSet, GlobSetBuilder};

#[derive(Clone)]
pub struct FileFilters {
    exclude: GlobSet,
    include: Option<GlobSet>,
}

impl FileFilters {
    pub fn new(
        excludes: &[String],
        includes: &[String],
    ) -> anyhow::Result<Self> {
        let mut exclude_builder = GlobSetBuilder::new();

        for pattern in excludes {
            exclude_builder.add(Glob::new(pattern)?);

            // Поддержка исключения директорий на любой глубине.
            exclude_builder.add(
                Glob::new(&format!("**/{pattern}"))?
            );

            exclude_builder.add(
                Glob::new(&format!("**/{pattern}/**"))?
            );
        }

        let exclude = exclude_builder.build()?;

        let include = if includes.is_empty() {
            None
        } else {
            let mut builder = GlobSetBuilder::new();

            for pattern in includes {
                builder.add(Glob::new(pattern)?);
            }

            Some(builder.build()?)
        };

        Ok(Self {
            exclude,
            include,
        })
    }

    pub fn is_excluded(&self, path: &Path) -> bool {
        self.exclude.is_match(path)
    }

    pub fn is_included(&self, path: &Path) -> bool {
        match &self.include {
            Some(include) => include.is_match(path),
            None => true,
        }
    }
}