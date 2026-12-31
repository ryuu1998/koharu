use koharu_llm::{
    Size,
    rig::{driver::DynModel, operation::Completion},
};

use super::TranslatorConfig;
use crate::gpu::{Key, Models};

/// A language model's room: one conversation at a time, of text unless
/// translation shows it pages.
const LANGUAGE: Size = Size {
    sequences: 1,
    context: 32_768,
    images: false,
};

/// The most pages an independent run has one of Koharu's models translate at
/// once.
pub(crate) const PAGES: usize = 4;

/// A model's room for an independent run: `LANGUAGE`'s, shared out, so it
/// takes no more memory. A page without the ones before it needs little.
const APART: Size = Size {
    sequences: PAGES as u32,
    context: LANGUAGE.context / PAGES as u32,
    images: false,
};

/// The key of the model `key` names with room for an independent run's pages,
/// which is another load.
pub(crate) fn apart(key: &Key) -> Key {
    Key {
        stage: key.stage,
        name: format!("{} for pages apart", key.name),
    }
}

/// Koharu's model `key` names, with room for an independent run's pages when
/// they're `alone`. It stays loaded in one of the two forms.
pub(super) fn local(
    models: &mut Models,
    key: &Key,
    config: &TranslatorConfig,
    alone: bool,
) -> anyhow::Result<DynModel<Completion>> {
    let pages = apart(key);
    let (wanted, other, size) = match alone {
        true => (&pages, key, APART),
        false => (key, &pages, LANGUAGE),
    };
    models.remove(other);
    let size = Size {
        images: config.vision,
        ..size
    };
    let model = models.get(wanted, |_| koharu_llm::connect(&config.model, size))?;
    Ok(DynModel::clone(model))
}

/// The hosted model `reference` names, connected; it has no room to size.
pub(super) async fn hosted(reference: &str) -> anyhow::Result<DynModel<Completion>> {
    koharu_llm::connect(reference, LANGUAGE).await
}
