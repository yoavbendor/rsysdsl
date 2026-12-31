//! The review of requirements for a page: text in, JSON out.
//!
//! The page writes the text to a buffer of [`alloc`], calls [`review`], and reads the JSON of a
//! [`sysml_micro::RequirementReview`] at [`output_ptr`].

use std::cell::RefCell;

thread_local! {
    static OUTPUT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

#[no_mangle]
pub extern "C" fn alloc(len: usize) -> *mut u8 {
    let mut buf = Vec::with_capacity(len);
    let ptr = buf.as_mut_ptr();
    std::mem::forget(buf);
    ptr
}

/// Reviews the UTF-8 text at `(ptr, len)`, frees it, and gives the length of the JSON.
///
/// # Safety
/// `ptr` is from [`alloc`] with the same `len`, and all of it is written.
#[no_mangle]
pub unsafe extern "C" fn review(ptr: *mut u8, len: usize) -> usize {
    let text = Vec::from_raw_parts(ptr, len, len);
    let json = review_json(&String::from_utf8_lossy(&text));
    OUTPUT.with(|out| {
        *out.borrow_mut() = json.into_bytes();
        out.borrow().len()
    })
}

#[no_mangle]
pub extern "C" fn output_ptr() -> *const u8 {
    OUTPUT.with(|out| out.borrow().as_ptr())
}

fn review_json(text: &str) -> String {
    let review = sysml_micro::review_requirements(text);
    serde_json::to_string(&review).expect("names, numbers and texts")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_goes_in_and_json_comes_out() {
        let text = include_bytes!("../warehouse_robot.msysml");
        let json = unsafe {
            let ptr = alloc(text.len());
            ptr.copy_from_nonoverlapping(text.as_ptr(), text.len());
            let len = review(ptr, text.len());
            std::slice::from_raw_parts(output_ptr(), len).to_vec()
        };
        let review: serde_json::Value = serde_json::from_slice(&json).unwrap();
        assert_eq!(review["is_read"], true);
        assert_eq!(review["requirements"].as_array().unwrap().len(), 14);
        assert!(review["sysml"]
            .as_str()
            .unwrap()
            .contains("package WarehouseRobot"));
    }
}
