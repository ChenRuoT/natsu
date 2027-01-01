use super::*;
use std::io::Write;
use zip::{ZipWriter, write::SimpleFileOptions};

fn pack(parts: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for &(path, data) in parts {
        zip.start_file(path, SimpleFileOptions::default()).unwrap();
        zip.write_all(data).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

#[test]
fn document_preview_docx_reflows_chinese_runs_tables_and_only_local_pictures() {
    let bytes = pack(&[
        ("word/document.xml",r#"<w:document xmlns:w="word" xmlns:r="rel" xmlns:a="draw"><w:body>
        <w:p><w:pPr><w:pStyle w:val="Heading1"/><w:jc w:val="center"/></w:pPr>
        <w:r><w:rPr><w:b/><w:i/></w:rPr><w:t>中文标题</w:t></w:r>
        <w:r><w:br/><w:t>正文</w:t><w:instrText>not displayed</w:instrText></w:r></w:p>
        <w:tbl><w:tr><w:tc><w:p><w:r><w:t>表格</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
        <w:p><w:r><w:drawing><a:blip r:embed="a"/></w:drawing>
        <w:drawing><a:blip r:embed="b"/></w:drawing><w:drawing><a:blip r:link="c"/></w:drawing></w:r></w:p>
        </w:body></w:document>"#.as_bytes()),
        ("word/_rels/document.xml.rels", br#"<Relationships>
        <Relationship Id="a" Target="media/a.png" Type="test/image"/>
        <Relationship Id="b" Target="media/a.png" TargetMode="External" Type="test/image"/>
        <Relationship Id="c" Target="https://example.invalid/img" TargetMode="External" Type="test/image"/>
        </Relationships>"#),
        ("word/media/a.png",include_bytes!("../../../../assets/natsu.png")),
        ("word/vbaProject.bin", b"ignored"),
    ]);
    let content = read(&bytes, false).unwrap();
    assert_eq!(content.images.len(), 1);
    let [
        Row::Paragraph(title),
        Row::Table(cells),
        Row::Paragraph(pic),
    ] = &content.rows[..]
    else {
        panic!()
    };
    assert!(title.heading && title.center);
    assert_eq!(title.text, "中文标题\n正文");
    assert_eq!(title.spans[0].1.font_weight, Some(FontWeight::BOLD));
    assert_eq!(cells[0][0].text, "表格");
    assert_eq!(pic.pictures, [Some(0), None, None]);
}

#[test]
fn document_preview_word_rejects_dtd_corruption_and_inflated_xml() {
    for legacy in [true, false] {
        assert!(read(b"broken", legacy).is_err());
    }
    let xml = br#"<!DOCTYPE x [<!ENTITY x SYSTEM "file:///missing">]><document><body><p>&x;</p></body></document>"#;
    assert!(read(&pack(&[("word/document.xml", xml)]), false).is_err());
    let large = pack(&[("word/document.xml", &vec![b' '; 8 * MIB + 1])]);
    assert_eq!(read(&large, false).err(), Some(limit()));
}

#[test]
fn document_preview_doc_reads_only_the_main_story_and_rejects_encryption() {
    // One compressed and one UTF-16 piece. The tail belongs to a different story.
    let mut doc = vec![0; 560];
    doc[..4].copy_from_slice(&[0xec, 0xa5, 0xc1, 0]);
    doc[76] = 6;
    doc[422] = 33;
    doc[512..515].copy_from_slice(b"Hi ");
    for (slot, code) in doc[520..]
        .as_chunks_mut::<2>()
        .0
        .iter_mut()
        .zip("中文\rsecret".encode_utf16())
    {
        slot.copy_from_slice(&code.to_le_bytes());
    }
    let mut table = vec![2, 28, 0, 0, 0];
    for cp in [0u32, 3, 12] {
        table.extend(cp.to_le_bytes());
    }
    for fc in [0x40000400u32, 520] {
        table.extend([0, 0]);
        table.extend(fc.to_le_bytes());
        table.extend([0, 0]);
    }
    let compound = |doc: &[u8]| {
        let mut file = cfb::CompoundFile::create(Cursor::new(Vec::new())).unwrap();
        file.create_stream("WordDocument")
            .unwrap()
            .write_all(doc)
            .unwrap();
        file.create_stream("0Table")
            .unwrap()
            .write_all(&table)
            .unwrap();
        file.into_inner().into_inner()
    };
    let content = read(&compound(&doc), true).unwrap();
    let [Row::Paragraph(p)] = &content.rows[..] else {
        panic!()
    };
    assert_eq!(p.text, "Hi 中文");
    doc[11] = 1;
    assert_eq!(read(&compound(&doc), true).err(), Some(encrypted()));
}
