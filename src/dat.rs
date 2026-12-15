use std::io;

use quick_xml::escape::resolve_xml_entity;
use quick_xml::events::{BytesDecl, BytesStart, Event};
use quick_xml::{Reader, XmlVersion};

use crate::plan::{CatalogHeader, GameSet, Hashes, MAX_PLAN_RECORDS, Rom};

const MAX_XML_DEPTH: usize = 64;

#[derive(Default)]
pub(crate) struct Dat {
    pub header: CatalogHeader,
    pub sets: Vec<GameSet>,
}

pub(crate) fn parse(input: &str) -> io::Result<Dat> {
    parse_with_record_limit(input, MAX_PLAN_RECORDS)
}

fn parse_with_record_limit(input: &str, record_limit: usize) -> io::Result<Dat> {
    if let Some((offset, _)) = input
        .char_indices()
        .find(|&(_, character)| !is_xml_character(character))
    {
        return Err(invalid_data(format!(
            "invalid literal XML character at byte {offset}"
        )));
    }

    let mut reader = Reader::from_str(input);
    reader.config_mut().check_comments = true;
    // quick-xml consumes the BOM without counting it in its positions.
    let xml = input.strip_prefix('\u{feff}').unwrap_or(input);
    let mut parser = Parser {
        record_limit,
        ..Parser::default()
    };

    loop {
        let offset = reader.buffer_position();
        let event = reader.read_event().map_err(|error| {
            invalid_data(format!("XML at byte {}: {error}", reader.error_position()))
        })?;
        if matches!(event, Event::Eof) {
            return parser.finish();
        }
        let remaining = usize::try_from(offset)
            .ok()
            .and_then(|offset| xml.get(offset..))
            .ok_or_else(|| invalid_data("invalid XML reader position"))?;
        parser
            .accept(event, offset, remaining)
            .map_err(|error| invalid_data(format!("DAT at byte {offset}: {error}")))?;
    }
}

#[derive(Default)]
struct Parser {
    dat: Dat,
    elements: Vec<Element>,
    root_seen: bool,
    header_seen: bool,
    doctype_seen: bool,
    record_limit: usize,
    record_count: usize,
}

enum Element {
    Datafile,
    Header,
    Set,
    Text(TextField, String),
    Component,
    Ignored,
}

enum TextField {
    CatalogName,
    CatalogDescription,
    CatalogVersion,
    CatalogAuthor,
    SetDescription,
}

impl Parser {
    fn accept(&mut self, event: Event<'_>, offset: u64, remaining: &str) -> io::Result<()> {
        let opens_element = matches!(event, Event::Start(_));
        match event {
            Event::Start(tag) | Event::Empty(tag) => {
                self.open_element(&tag)?;
                if !opens_element {
                    self.close_element()?;
                }
            }
            Event::End(_) => self.close_element()?,
            Event::Text(text) => {
                if text.contains("]]>") {
                    return Err(invalid_data("']]>' is only allowed as a CDATA terminator"));
                }
                self.accept_text(&text.xml10_content())?;
            }
            Event::CData(text) => {
                if self.elements.is_empty() {
                    return Err(invalid_data("CDATA must be inside <datafile>"));
                }
                self.accept_text(&text.xml10_content())?;
            }
            Event::GeneralRef(reference) => {
                if self.elements.is_empty() {
                    return Err(invalid_data("XML references must be inside <datafile>"));
                }
                if let Some(character) = reference.resolve_char_ref().map_err(invalid_xml)? {
                    if !is_xml_character(character) {
                        return Err(invalid_data("invalid XML character reference in text"));
                    }
                    let mut utf8 = [0; 4];
                    self.accept_text(character.encode_utf8(&mut utf8))?;
                } else {
                    let name = reference.as_ref();
                    let text = resolve_xml_entity(name)
                        .ok_or_else(|| invalid_data(format!("unknown XML entity {name:?}")))?;
                    self.accept_text(text)?;
                }
            }
            Event::Decl(declaration) => {
                if offset != 0 {
                    return Err(invalid_data("the XML declaration must start the document"));
                }
                validate_declaration(&declaration)?;
            }
            Event::DocType(doctype) => {
                if self.root_seen || self.doctype_seen {
                    return Err(invalid_data(
                        "only one DOCTYPE is allowed before <datafile>",
                    ));
                }
                if !remaining
                    .strip_prefix("<!DOCTYPE")
                    .is_some_and(|content| content.starts_with(is_xml_whitespace))
                {
                    return Err(invalid_data("invalid Logiqx DOCTYPE declaration"));
                }
                validate_doctype(&doctype)?;
                self.doctype_seen = true;
            }
            Event::Comment(comment) => {
                if comment.ends_with('-') {
                    return Err(invalid_data("an XML comment cannot end in a hyphen"));
                }
            }
            Event::PI(instruction) => {
                if !is_xml_name(instruction.target())
                    || instruction.target().eq_ignore_ascii_case("xml")
                {
                    return Err(invalid_data("invalid XML processing instruction target"));
                }
            }
            Event::Eof => {}
        }
        Ok(())
    }

    fn open_element(&mut self, tag: &BytesStart<'_>) -> io::Result<()> {
        if self.elements.len() == MAX_XML_DEPTH {
            return Err(invalid_data(format!(
                "XML nesting exceeds {MAX_XML_DEPTH} elements"
            )));
        }
        let name = tag.name().into_inner();
        if !is_xml_name(name) {
            return Err(invalid_data("invalid XML element name"));
        }
        let element = match (self.elements.last(), name) {
            (None, "datafile") if !self.root_seen => {
                self.root_seen = true;
                Element::Datafile
            }
            (None, _) => return Err(invalid_data("expected exactly one <datafile> root")),
            (Some(Element::Datafile), "header") => {
                if self.header_seen {
                    return Err(invalid_data("multiple <header> elements in <datafile>"));
                }
                self.header_seen = true;
                Element::Header
            }
            (Some(Element::Datafile), "game" | "machine") => {
                self.count_record(name)?;
                self.dat.sets.push(read_set(tag)?);
                self.elements.push(Element::Set);
                return Ok(());
            }
            (Some(Element::Header), "name") => text_field(TextField::CatalogName),
            (Some(Element::Header), "description") => text_field(TextField::CatalogDescription),
            (Some(Element::Header), "version") => text_field(TextField::CatalogVersion),
            (Some(Element::Header), "author") => text_field(TextField::CatalogAuthor),
            (Some(Element::Set), "description") => text_field(TextField::SetDescription),
            (Some(Element::Set), "rom") => {
                self.count_record(name)?;
                let rom = read_rom(tag)?;
                self.current_set()?.roms.push(rom);
                self.elements.push(Element::Component);
                return Ok(());
            }
            (Some(Element::Set), "disk" | "sample") => {
                self.count_record(name)?;
                let [component_name] = read_attributes(tag, ["name"])?;
                let note = match component_name {
                    Some(component_name) => format!("Unsupported {name} entry {component_name:?}"),
                    None => format!("Unsupported {name} entry"),
                };
                self.current_set()?.unsupported.push(note);
                self.elements.push(Element::Component);
                return Ok(());
            }
            (_, "datafile" | "header" | "game" | "machine" | "rom" | "disk" | "sample") => {
                return Err(invalid_data(format!(
                    "<{name}> is in an invalid DAT position"
                )));
            }
            (Some(Element::Text(..) | Element::Component), _) => {
                return Err(invalid_data(
                    "unexpected child of a DAT text field or component",
                ));
            }
            _ => Element::Ignored,
        };
        read_attributes(tag, [])?;
        self.elements.push(element);
        Ok(())
    }

    fn accept_text(&mut self, text: &str) -> io::Result<()> {
        match self.elements.last_mut() {
            Some(Element::Text(_, value)) => value.push_str(text),
            Some(Element::Ignored) => {}
            _ if text.chars().all(is_xml_whitespace) => {}
            _ => return Err(invalid_data("unexpected text outside a DAT text field")),
        }
        Ok(())
    }

    fn close_element(&mut self) -> io::Result<()> {
        let element = self
            .elements
            .pop()
            .ok_or_else(|| invalid_data("unexpected closing XML element"))?;
        if let Element::Text(field, value) = element {
            let (label, destination) = match field {
                TextField::CatalogName => ("header name", &mut self.dat.header.name),
                TextField::CatalogDescription => {
                    ("header description", &mut self.dat.header.description)
                }
                TextField::CatalogVersion => ("header version", &mut self.dat.header.version),
                TextField::CatalogAuthor => ("header author", &mut self.dat.header.author),
                TextField::SetDescription => {
                    ("set description", &mut self.current_set()?.description)
                }
            };
            if destination.replace(value).is_some() {
                return Err(invalid_data(format!("duplicate {label}")));
            }
        }
        Ok(())
    }

    fn current_set(&mut self) -> io::Result<&mut GameSet> {
        self.dat
            .sets
            .last_mut()
            .ok_or_else(|| invalid_data("DAT component without a set"))
    }

    fn count_record(&mut self, element: &str) -> io::Result<()> {
        if self.record_count == self.record_limit {
            return Err(invalid_data(format!(
                "DAT record limit of {} exceeded while reading <{element}>",
                self.record_limit
            )));
        }
        self.record_count += 1;
        Ok(())
    }

    fn finish(self) -> io::Result<Dat> {
        if !self.root_seen {
            return Err(invalid_data("missing <datafile> root"));
        }
        if !self.elements.is_empty() {
            return Err(invalid_data("unexpected end of XML before </datafile>"));
        }
        Ok(self.dat)
    }
}

fn text_field(field: TextField) -> Element {
    Element::Text(field, String::new())
}

fn read_set(tag: &BytesStart<'_>) -> io::Result<GameSet> {
    let [name, clone_of, rom_of, sample_of] =
        read_attributes(tag, ["name", "cloneof", "romof", "sampleof"])?;
    let name = required_name(name, tag.name().into_inner())?;
    Ok(GameSet {
        name,
        description: None,
        clone_of,
        rom_of,
        sample_of,
        roms: Vec::new(),
        unsupported: Vec::new(),
    })
}

fn read_rom(tag: &BytesStart<'_>) -> io::Result<Rom> {
    let [name, size, crc32, md5, sha1, sha256, merge, status] = read_attributes(
        tag,
        [
            "name", "size", "crc", "md5", "sha1", "sha256", "merge", "status",
        ],
    )?;
    let name = required_name(name, "rom")?;
    let size = size
        .as_deref()
        .map(|value| {
            let invalid_size = || {
                invalid_data(format!(
                    "ROM {name:?} size must be an unsigned decimal integer that fits in u64"
                ))
            };
            if !value.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err(invalid_size());
            }
            value.parse::<u64>().map_err(|_| invalid_size())
        })
        .transpose()?;
    Ok(Rom {
        name,
        size,
        hashes: Hashes {
            crc32,
            md5,
            sha1,
            sha256,
        },
        merge,
        status,
        source: None,
        skipped: false,
        region_excluded: false,
        evidence: None,
    })
}

fn required_name(value: Option<String>, element: &str) -> io::Result<String> {
    value
        .filter(|name| !name.trim().is_empty())
        .ok_or_else(|| invalid_data(format!("<{element}> requires a nonempty name attribute")))
}

fn read_attributes<const N: usize>(
    tag: &BytesStart<'_>,
    keys: [&str; N],
) -> io::Result<[Option<String>; N]> {
    let mut values = std::array::from_fn(|_| None);
    validate_attribute_spacing(tag.attributes_raw())?;
    for attribute in tag.attributes() {
        let attribute = attribute.map_err(invalid_xml)?;
        let key = attribute.key.into_inner();
        if !is_xml_name(key) || attribute.value.contains('<') {
            return Err(invalid_data("invalid XML attribute name or value"));
        }
        let value = attribute
            .normalized_value(XmlVersion::Explicit1_0)
            .map_err(invalid_xml)?;
        if !value.chars().all(is_xml_character) {
            return Err(invalid_data("invalid XML character in attribute value"));
        }
        if let Some(index) = keys.iter().position(|name| *name == key) {
            values[index] = Some(value.into_owned());
        }
    }
    Ok(values)
}

fn validate_attribute_spacing(raw: &str) -> io::Result<()> {
    let mut quote = None;
    let mut characters = raw.chars().peekable();
    while let Some(character) = characters.next() {
        match quote {
            Some(delimiter) if delimiter == character => {
                quote = None;
                if characters
                    .peek()
                    .is_some_and(|next| !is_xml_whitespace(*next))
                {
                    return Err(invalid_data(
                        "XML attributes must be separated by whitespace",
                    ));
                }
            }
            None if matches!(character, '\'' | '"') => quote = Some(character),
            _ => {}
        }
    }
    Ok(())
}

fn validate_declaration(declaration: &BytesDecl<'_>) -> io::Result<()> {
    if declaration.version().map_err(invalid_xml)?.as_ref() != "1.0" {
        return Err(invalid_data(
            "DAT XML version must be 1.0. Export the DAT as XML 1.0.",
        ));
    }
    let tag = BytesStart::from_content(declaration.as_ref(), 3);
    validate_attribute_spacing(tag.attributes_raw())?;
    let mut encoding_seen = false;
    let mut standalone_seen = false;
    for (index, attribute) in tag.attributes().enumerate() {
        let attribute = attribute.map_err(invalid_xml)?;
        match (index, attribute.key.into_inner()) {
            (0, "version") => {}
            (_, "encoding") if !encoding_seen && !standalone_seen => {
                if !attribute.value.eq_ignore_ascii_case("UTF-8") {
                    return Err(invalid_data("DAT XML encoding must be UTF-8"));
                }
                encoding_seen = true;
            }
            (_, "standalone") if !standalone_seen && matches!(&*attribute.value, "yes" | "no") => {
                standalone_seen = true;
            }
            _ => return Err(invalid_data("invalid XML declaration attribute")),
        }
    }
    Ok(())
}

// External identifiers are syntax only. The reader never opens a DTD or expands its entities.
fn validate_doctype(doctype: &str) -> io::Result<()> {
    let (name, remainder) = split_doctype_token(doctype);
    if name != "datafile" {
        return Err(invalid_data("DOCTYPE must declare datafile"));
    }
    let (identifier, remainder) =
        split_doctype_token(remainder.trim_start_matches(is_xml_whitespace));
    let remainder = match identifier {
        "" => remainder,
        "SYSTEM" => quoted_doctype_identifier(remainder)?.1,
        "PUBLIC" => {
            let (public_id, remainder) = quoted_doctype_identifier(remainder)?;
            if !public_id.bytes().all(is_pubid_char) {
                return Err(invalid_data(
                    "invalid character in DOCTYPE PUBLIC identifier",
                ));
            }
            quoted_doctype_identifier(remainder)?.1
        }
        _ => return Err(invalid_data("invalid Logiqx DOCTYPE identifier")),
    };
    let remainder = remainder.trim_start_matches(is_xml_whitespace);
    if remainder.starts_with('[') {
        return Err(invalid_data("internal XML DOCTYPE subsets are unsupported"));
    }
    if !remainder.is_empty() {
        return Err(invalid_data("unexpected content in Logiqx DOCTYPE"));
    }
    Ok(())
}

fn split_doctype_token(text: &str) -> (&str, &str) {
    let end = text
        .find(|character| is_xml_whitespace(character) || character == '[')
        .unwrap_or(text.len());
    text.split_at(end)
}

fn quoted_doctype_identifier(text: &str) -> io::Result<(&str, &str)> {
    let identifier = text
        .strip_prefix(is_xml_whitespace)
        .ok_or_else(|| invalid_data("expected whitespace and a quoted DOCTYPE identifier"))?
        .trim_start_matches(is_xml_whitespace);
    let mut characters = identifier.chars();
    let delimiter = characters
        .next()
        .filter(|character| matches!(character, '\'' | '"'))
        .ok_or_else(|| invalid_data("expected a quoted DOCTYPE identifier"))?;
    characters
        .as_str()
        .split_once(delimiter)
        .ok_or_else(|| invalid_data("unterminated quoted DOCTYPE identifier"))
}

fn is_pubid_char(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b"\r\n -'()+,./:=?;!*#@$_%".contains(&byte)
}

fn is_xml_whitespace(character: char) -> bool {
    matches!(character, ' ' | '\t' | '\r' | '\n')
}

fn is_xml_character(character: char) -> bool {
    matches!(
        character,
        '\t' | '\r' | '\n' | '\u{20}'..='\u{d7ff}' | '\u{e000}'..='\u{fffd}' | '\u{10000}'..='\u{10ffff}'
    )
}

fn is_xml_name(name: &str) -> bool {
    let mut characters = name.chars();
    characters.next().is_some_and(is_xml_name_start) && characters.all(|character| {
        is_xml_name_start(character)
            || matches!(
                character,
                '-' | '.' | '0'..='9' | '\u{b7}' | '\u{300}'..='\u{36f}' | '\u{203f}'..='\u{2040}'
            )
    })
}

fn is_xml_name_start(character: char) -> bool {
    matches!(
        character,
        ':' | 'A'..='Z' | '_' | 'a'..='z'
            | '\u{c0}'..='\u{d6}' | '\u{d8}'..='\u{f6}' | '\u{f8}'..='\u{2ff}'
            | '\u{370}'..='\u{37d}' | '\u{37f}'..='\u{1fff}' | '\u{200c}'..='\u{200d}'
            | '\u{2070}'..='\u{218f}' | '\u{2c00}'..='\u{2fef}' | '\u{3001}'..='\u{d7ff}'
            | '\u{f900}'..='\u{fdcf}' | '\u{fdf0}'..='\u{fffd}' | '\u{10000}'..='\u{effff}'
    )
}

fn invalid_data(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

fn invalid_xml(error: impl std::fmt::Display) -> io::Error {
    invalid_data(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_logiqx_metadata_and_keeps_explicit_rom_rows_in_order() {
        let input = concat!(
            "\u{feff}",
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE datafile PUBLIC "-//Logiqx//DTD ROM Management Datafile//EN" "https://example.invalid/datafile.dtd">
<datafile xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xsi:noNamespaceSchemaLocation="datafile.xsd">
    <header>
        <name>Example &amp; Co.</name>
        <description>Catalog &#x2603;<![CDATA[ & extras]]></description>
        <version>20261203</version>
        <author>Metadata &#65;uthor</author>
        <clrmamepro><name>Ignored</name></clrmamepro>
    </header>
    <game name="example &quot;clone&quot;" cloneof="absent" romof="absent">
        <description>Example &lt;clone&gt;</description>
        <rom name="demo&#x2e;rom" size="8" crc="ABCDEF01"
            md5="0123456789abcdef0123456789abcdef"
            sha1="0123456789abcdef0123456789abcdef01234567"
            sha256="0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
            merge="parent&apos;s.rom" status="baddump"/>
        <rom name="review.rom"/>
        <driver status="good"/>
    </game>
    <machine name="disc-only">
        <disk name="demo.chd"/>
        <sample name="demo.wav"/>
    </machine>
</datafile>
<!-- trailing comments are legal -->"#
        );
        let dat = parse(input).unwrap();
        assert_eq!(dat.header.name.as_deref(), Some("Example & Co."));
        assert_eq!(
            dat.header.description.as_deref(),
            Some("Catalog ☃ & extras")
        );
        assert_eq!(dat.header.version.as_deref(), Some("20261203"));
        assert_eq!(dat.header.author.as_deref(), Some("Metadata Author"));

        let [game, machine] = dat.sets.as_slice() else {
            panic!("expected one game followed by one machine");
        };
        assert_eq!(game.name, "example \"clone\"");
        assert_eq!(game.clone_of.as_deref(), Some("absent"));
        assert_eq!(game.rom_of.as_deref(), Some("absent"));
        assert_eq!(game.description.as_deref(), Some("Example <clone>"));
        let [rom, review] = game.roms.as_slice() else {
            panic!("expected two explicit ROM rows");
        };
        assert_eq!(rom.name, "demo.rom");
        assert_eq!(rom.size, Some(8));
        assert_eq!(rom.hashes.crc32.as_deref(), Some("ABCDEF01"));
        assert_eq!(
            rom.hashes.md5.as_deref(),
            Some("0123456789abcdef0123456789abcdef")
        );
        assert_eq!(
            rom.hashes.sha1.as_deref(),
            Some("0123456789abcdef0123456789abcdef01234567")
        );
        assert_eq!(
            rom.hashes.sha256.as_deref(),
            Some("0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef")
        );
        assert_eq!(rom.merge.as_deref(), Some("parent's.rom"));
        assert_eq!(rom.status.as_deref(), Some("baddump"));
        assert!(rom.source.is_none());
        assert_eq!(review.name, "review.rom");
        assert!(review.size.is_none());
        assert!(review.hashes.crc32.is_none());
        assert!(game.unsupported.is_empty());

        assert_eq!(machine.name, "disc-only");
        assert!(machine.roms.is_empty());
        assert_eq!(
            machine.unsupported,
            [
                "Unsupported disk entry \"demo.chd\"",
                "Unsupported sample entry \"demo.wav\""
            ]
        );
    }

    #[test]
    fn accepts_a_headerless_partial_dat_with_a_system_dtd() {
        let input = r#"<!DOCTYPE datafile SYSTEM "https://example.invalid/datafile^test.dtd">
<datafile><game name="child" romof="unlisted-parent"><rom name="child.rom" merge="shared.rom"/></game></datafile>"#;
        let dat = parse(input).unwrap();
        assert!(dat.header.name.is_none());
        let [child] = dat.sets.as_slice() else {
            panic!("expected only the child set");
        };
        assert_eq!(child.rom_of.as_deref(), Some("unlisted-parent"));
        assert_eq!(child.roms[0].merge.as_deref(), Some("shared.rom"));
    }

    #[test]
    fn rejects_malformed_and_incomplete_input() {
        for (input, expected) in [
            ("<datafile><game name='demo'/>", "unexpected end"),
            ("<datafile><header></datafile>", "expected"),
            ("<datafile/><datafile/>", "exactly one"),
            ("<datafile/>garbage", "unexpected text"),
            (
                "<datafile><header/><header/></datafile>",
                "multiple <header>",
            ),
            ("<datafile><machine/></datafile>", "nonempty name"),
            (
                "<datafile><game name='g'><rom/></game></datafile>",
                "nonempty name",
            ),
            (
                "<datafile><game name='g'><rom name='a' size='+1'/></game></datafile>",
                "unsigned decimal",
            ),
            (
                "<datafile><game name='g'><rom name='a' size='18446744073709551616'/></game></datafile>",
                "unsigned decimal",
            ),
            (
                "<!DOCTYPE datafile [<!ENTITY local 'text'>]><datafile/>",
                "internal XML DOCTYPE",
            ),
            (
                "<!DOCTYPE datafile PUBLIC 'bad^id' 'test.dtd'><datafile/>",
                "DOCTYPE PUBLIC identifier",
            ),
            (
                "<?xml version='1.1'?><datafile/>",
                "Export the DAT as XML 1.0",
            ),
            (
                "<datafile><extension>&unknown;</extension></datafile>",
                "unknown XML entity",
            ),
            ("<datafile extension='&unknown;'/>", "unrecognized entity"),
            (
                "<datafile><header version='1'author='a'/></datafile>",
                "separated by whitespace",
            ),
            (
                "<datafile><!--\u{1}--></datafile>",
                "invalid literal XML character",
            ),
            ("<datafile>&#x1;</datafile>", "invalid XML character"),
        ] {
            let Err(error) = parse(input) else {
                panic!("unexpected success for {input}");
            };
            assert_eq!(error.kind(), io::ErrorKind::InvalidData);
            assert!(error.to_string().contains(expected), "{input}: {error}");
        }
    }

    #[test]
    fn rejects_misplaced_dat_elements_even_inside_extension_metadata() {
        for (input, element) in [
            ("<datafile><datafile/></datafile>", "datafile"),
            (
                "<datafile><extension><header/></extension></datafile>",
                "header",
            ),
            (
                "<datafile><header><game name='g'/></header></datafile>",
                "game",
            ),
            (
                "<datafile><game name='g'><machine name='m'/></game></datafile>",
                "machine",
            ),
            ("<datafile><rom name='loose.rom'/></datafile>", "rom"),
            (
                "<datafile><game name='g'><extension><rom name='hidden.rom'/></extension></game></datafile>",
                "rom",
            ),
            (
                "<datafile><extension><disk name='d'/></extension></datafile>",
                "disk",
            ),
            ("<datafile><sample name='s'/></datafile>", "sample"),
        ] {
            let Err(error) = parse(input) else {
                panic!("unexpected success for {input}");
            };
            assert_eq!(error.kind(), io::ErrorKind::InvalidData);
            assert!(
                error
                    .to_string()
                    .contains(&format!("<{element}> is in an invalid DAT position"))
            );
        }
    }

    #[test]
    fn all_set_and_component_rows_share_the_record_limit() {
        let input = "<datafile><game name='game'><rom name='r'/><disk name='d'/><sample name='s'/></game><machine name='machine'/></datafile>";
        let elements = ["game", "rom", "disk", "sample", "machine"];
        for (limit, element) in elements.iter().enumerate() {
            let Err(error) = parse_with_record_limit(input, limit) else {
                panic!("unexpected success at record limit {limit}");
            };
            assert_eq!(error.kind(), io::ErrorKind::InvalidData);
            assert!(error.to_string().contains(&format!(
                "DAT record limit of {limit} exceeded while reading <{element}>"
            )));
        }
        assert!(parse_with_record_limit(input, elements.len()).is_ok());
    }

    #[test]
    fn limits_nesting_even_in_ignored_metadata() {
        let input = format!(
            "<datafile>{}{}</datafile>",
            "<extension>".repeat(MAX_XML_DEPTH),
            "</extension>".repeat(MAX_XML_DEPTH),
        );
        let Err(error) = parse(&input) else {
            panic!("unexpected success for deeply nested markup");
        };
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert!(error.to_string().contains("XML nesting exceeds"));
    }
}
