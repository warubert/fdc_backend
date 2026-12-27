use super::{
    PHOTO_MAX_BYTES, PhotoError, PhotoFormat, VariantPhotoId, validate_photo, validate_photo_order,
};
use uuid::Uuid;

const JPEG: &[u8] = &[0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10];
const PNG: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00];
const WEBP: &[u8] = b"RIFF\x24\x00\x00\x00WEBPVP8 ";

#[test]
fn photo_format_is_detected_by_the_file_signature() {
    assert_eq!(validate_photo(JPEG), Ok(PhotoFormat::Jpeg));
    assert_eq!(validate_photo(PNG), Ok(PhotoFormat::Png));
    assert_eq!(validate_photo(WEBP), Ok(PhotoFormat::Webp));
    assert_eq!(PhotoFormat::Jpeg.content_type(), "image/jpeg");
    assert_eq!(PhotoFormat::Png.content_type(), "image/png");
    assert_eq!(PhotoFormat::Webp.content_type(), "image/webp");
    for format in [PhotoFormat::Jpeg, PhotoFormat::Png, PhotoFormat::Webp] {
        assert_eq!(
            PhotoFormat::from_content_type(format.content_type()),
            Some(format)
        );
    }
    assert_eq!(PhotoFormat::from_content_type("image/gif"), None);
}

#[test]
fn other_files_and_empty_bodies_are_rejected() {
    assert_eq!(validate_photo(b""), Err(PhotoError::Empty));
    assert_eq!(
        validate_photo(b"GIF89a....."),
        Err(PhotoError::UnsupportedType)
    );
    assert_eq!(
        validate_photo(b"<svg></svg>"),
        Err(PhotoError::UnsupportedType)
    );
    assert_eq!(
        validate_photo(b"RIFF\x24\x00\x00\x00WAVEfmt "),
        Err(PhotoError::UnsupportedType)
    );
    assert_eq!(validate_photo(&JPEG[..2]), Err(PhotoError::UnsupportedType));
}

#[test]
fn photos_are_limited_in_size() {
    let mut largest = vec![0_u8; PHOTO_MAX_BYTES];
    largest[..JPEG.len()].copy_from_slice(JPEG);
    assert_eq!(validate_photo(&largest), Ok(PhotoFormat::Jpeg));
    largest.push(0);
    assert_eq!(validate_photo(&largest), Err(PhotoError::TooLarge));
}

#[test]
fn a_new_order_must_list_every_current_photo_once() {
    let current = [
        VariantPhotoId(Uuid::new_v4()),
        VariantPhotoId(Uuid::new_v4()),
        VariantPhotoId(Uuid::new_v4()),
    ];
    let reversed = [current[2], current[1], current[0]];
    assert_eq!(validate_photo_order(&current, &reversed), Ok(()));
    assert_eq!(validate_photo_order(&[], &[]), Ok(()));

    let missing = [current[0], current[1]];
    let repeated = [current[0], current[1], current[1]];
    let foreign = [current[0], current[1], VariantPhotoId(Uuid::new_v4())];
    let extra = [
        current[0],
        current[1],
        current[2],
        VariantPhotoId(Uuid::new_v4()),
    ];
    for invalid in [&missing[..], &repeated, &foreign, &extra] {
        assert_eq!(
            validate_photo_order(&current, invalid),
            Err(PhotoError::InvalidOrder)
        );
    }
}
