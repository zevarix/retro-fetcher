//! Extract item and file locators from public Internet Archive links.

use std::io;

use crate::plan::{validate_internet_archive_file_path, validate_internet_archive_item_id};

const MAX_URL_BYTES: usize = 8 * 1024;

#[derive(Debug)]
pub(crate) struct ArchiveUrl {
    pub(crate) item_id: String,
    pub(crate) file_path: Option<String>,
}

pub(crate) fn parse(input: &str) -> io::Result<ArchiveUrl> {
    if input.len() > MAX_URL_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Internet Archive links may be up to 8 KiB",
        ));
    }
    if input
        .chars()
        .any(|character| matches!(character, ' ' | '\\') || character.is_control())
    {
        return Err(invalid_url());
    }

    let (url, _) = input.split_once(['?', '#']).unwrap_or((input, ""));
    let (scheme, address) = url.split_once("://").ok_or_else(invalid_url)?;
    let (authority, path) = address.split_once('/').ok_or_else(invalid_url)?;
    // The URL is only a locator input. The provider constructs its own HTTPS request.
    if !(scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http"))
        || !(authority.eq_ignore_ascii_case("archive.org")
            || authority.eq_ignore_ascii_case("www.archive.org"))
    {
        return Err(invalid_url());
    }

    let (endpoint, locator) = path.split_once('/').ok_or_else(invalid_url)?;
    let (item, file) = locator.split_once('/').unwrap_or((locator, ""));
    let file_path = match (endpoint, file) {
        ("details" | "download", "") => None,
        ("download", path) => {
            let file_path = decode_path(path)?;
            validate_internet_archive_file_path(&file_path).map_err(|_| invalid_url())?;
            Some(file_path)
        }
        _ => return Err(invalid_url()),
    };
    let item_id = decode_path(item)?;
    validate_internet_archive_item_id(&item_id).map_err(|_| invalid_url())?;
    Ok(ArchiveUrl { item_id, file_path })
}

fn decode_path(path: &str) -> io::Result<String> {
    if !path.contains('%') {
        return Ok(path.to_owned());
    }

    let mut decoded = Vec::with_capacity(path.len());
    let mut remaining = path.as_bytes();
    while let Some((&byte, tail)) = remaining.split_first() {
        if byte != b'%' {
            decoded.push(byte);
            remaining = tail;
            continue;
        }
        let (digits, tail) = tail.split_at_checked(2).ok_or_else(invalid_url)?;
        let mut decoded_byte = [0];
        hex::decode_to_slice(digits, &mut decoded_byte).map_err(|_| invalid_url())?;
        // Preserve the original path boundaries. An escape cannot add a separator.
        if matches!(decoded_byte[0], b'/' | b'\\') {
            return Err(invalid_url());
        }
        decoded.push(decoded_byte[0]);
        remaining = tail;
    }
    String::from_utf8(decoded).map_err(|_| invalid_url())
}

fn invalid_url() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "Enter an Internet Archive item or file link (archive.org/details/ITEM or archive.org/download/ITEM/FILE)",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_item_links_and_ignores_the_query_and_fragment() -> io::Result<()> {
        for input in [
            "https://archive.org/details/Example.Item_1",
            "http://www.archive.org/details/Example.Item_1/?tab=files#section/other",
            "HTTPS://ARCHIVE.ORG/download/Example.Item_1?path=/other/file",
            "https://www.archive.org/download/Example%2eItem_1/#/other/file",
        ] {
            let link = parse(input)?;
            assert_eq!(link.item_id, "Example.Item_1", "{input:?}");
            assert_eq!(link.file_path, None, "{input:?}");
        }
        Ok(())
    }

    #[test]
    fn preserves_exact_nested_file_paths_after_one_decode() -> io::Result<()> {
        for (input, expected) in [
            (
                "https://archive.org/download/Example/Tools/Read+Me%20%C3%A9%23%3F.txt?download=1#other/file",
                "Tools/Read+Me é#?.txt",
            ),
            (
                "https://archive.org/download/Example/資料/A%252FB%25.txt",
                "資料/A%2FB%.txt",
            ),
        ] {
            let link = parse(input)?;
            assert_eq!(link.item_id, "Example");
            assert_eq!(link.file_path.as_deref(), Some(expected), "{input:?}");
        }
        Ok(())
    }

    #[test]
    fn rejects_other_origins_and_unsupported_link_shapes() {
        for input in [
            "archive.org/download/item/file",
            "//archive.org/download/item/file",
            "ftp://archive.org/download/item/file",
            "https:///archive.org/download/item/file",
            "https://example.org/download/item/file",
            "https://archive.org.example.org/download/item/file",
            "https://archive.org@example.org/download/item/file",
            "https://example.org@archive.org/download/item/file",
            "https://archive.org:443/download/item/file",
            "https://archive.org./download/item/file",
            "https://archive%2eorg/download/item/file",
            "https://archive.org?next=/download/item/file",
            "https://archive.org#download/item/file",
            "https://archive.org/metadata/item",
            "https://archive.org/details/item/file",
            "https://archive.org/download//file",
        ] {
            assert_eq!(
                parse(input).unwrap_err().kind(),
                io::ErrorKind::InvalidInput,
                "{input:?}"
            );
        }
    }

    #[test]
    fn rejects_invalid_locator_paths_without_echoing_the_input() {
        for input in [
            "https://archive.org/details/%2e%2e",
            "https://archive.org/details/./",
            "https://archive.org/details/item%3F",
            "https://archive.org/download/item/folder//file",
            "https://archive.org/download/item/folder/file/",
            "https://archive.org/download/item/folder/../file",
            "https://archive.org/download/item/folder/%2E/file",
            "https://archive.org/download/item/folder/.%2e/file",
            "https://archive.org/download/item/folder%2Ffile",
            "https://archive.org/download/item/folder%5cfile",
            "https://archive.org/download/item/folder\\file",
            "https://archive.org/download/item/C%3A/file",
            "https://archive.org/download/item/file%",
            "https://archive.org/download/item/file%xy",
            "https://archive.org/download/item/file%ff",
            "https://archive.org/download/item/file%00",
            "https://archive.org/download/item/file%C2%85",
            "https://archive.org/download/item/file\n",
            "https://archive.org/download/item/raw space",
        ] {
            let error = parse(input).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{input:?}");
            assert!(!error.to_string().contains(input));
        }
    }

    #[test]
    fn bounds_the_whole_link_in_bytes() -> io::Result<()> {
        let prefix = "https://archive.org/details/item#a";
        let suffix = "é".repeat((MAX_URL_BYTES - prefix.len()) / "é".len());
        let input = format!("{prefix}{suffix}");
        assert_eq!(input.len(), MAX_URL_BYTES);
        assert_eq!(parse(&input)?.item_id, "item");
        let error = parse(&format!("{input}a")).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        assert!(error.to_string().contains("8 KiB"));
        Ok(())
    }
}
