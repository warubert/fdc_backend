use super::{InvalidPhotoOrder, VariantPhotoId, validate_photo_order};
use uuid::Uuid;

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
            Err(InvalidPhotoOrder)
        );
    }
}
