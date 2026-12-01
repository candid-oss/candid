// Darwin pthread/qos.h; both policies affect only the thread making the call.
const QOS_CLASS_BACKGROUND: u32 = 0x09;
const QOS_CLASS_UTILITY: u32 = 0x11;

unsafe extern "C" {
    fn pthread_set_qos_class_self_np(class: u32, relative_priority: i32) -> i32;
}

pub(crate) fn background() {
    let result = unsafe { pthread_set_qos_class_self_np(QOS_CLASS_BACKGROUND, 0) };
    if result != 0 {
        eprintln!("background scheduling unavailable: {result}");
    }
}

pub(crate) fn utility() {
    let _ = unsafe { pthread_set_qos_class_self_np(QOS_CLASS_UTILITY, 0) };
}
