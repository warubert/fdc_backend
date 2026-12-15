use super::{MAX_PAGE_OFFSET, is_valid_page};

#[test]
fn page_requires_bounded_limit_and_offset() {
    assert!(is_valid_page(1, 0));
    assert!(is_valid_page(100, MAX_PAGE_OFFSET));
    assert!(!is_valid_page(0, 0));
    assert!(!is_valid_page(101, 0));
    assert!(!is_valid_page(10, MAX_PAGE_OFFSET + 1));
    assert!(!is_valid_page(10, u32::MAX));
    assert_eq!(MAX_PAGE_OFFSET, 10_000);
}
