//! In a program of its own, because the corrected clock is shared by everything in a process.

use td_core::util::now_ms;

#[test]
fn a_wrong_clock_is_corrected() {
    let hour = 3_600_000;
    assert_eq!(
        td_core::util::follow_clock(now_ms() + 1000),
        0,
        "small differences are normal"
    );
    let real = now_ms();
    let error = td_core::util::follow_clock(real + 24 * hour);
    let corrected = now_ms();
    td_core::util::follow_clock(real);
    assert!(error > 23 * hour && corrected > real + 23 * hour);
}
