use anyhow::{Result, anyhow};
use glacier_commons::metadata::ResourceMetadata;
use tonytools::sweet::{SweetResource, hashlist::SweetHashList, report};

use crate::game::GameFiles;

pub fn convert_resource<T: SweetResource>(
	game: &impl GameFiles,
	hash_list: &SweetHashList,
	data: &[u8],
	metadata: &ResourceMetadata
) -> Result<T> {
	game.sweet_context(hash_list)
		.convert(data, metadata)
		.map_err(|e| anyhow!("Sweet error: {}", report(&e)))
}
