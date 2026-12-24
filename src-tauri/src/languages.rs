use anyhow::{Result, anyhow};
use glacier_commons::metadata::{LanguageCode, ResourceMetadata};
use tonytools::sweet::{SweetResource, hashlist::SweetHashList, report};

use crate::game::GameFiles;

pub fn lang(code: &str) -> LanguageCode {
	LanguageCode::try_from(code).expect("invalid language code")
}

pub fn convert_resource<T: SweetResource>(
	game: &impl GameFiles,
	hash_list: &SweetHashList,
	data: &[u8],
	metadata: &ResourceMetadata
) -> Result<T> {
	game.smf_context()
		.sweet_context(hash_list)
		.convert(data, metadata)
		.map_err(|e| anyhow!("Sweet error: {}", report(&e)))
}
