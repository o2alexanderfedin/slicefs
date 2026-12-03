//! The device path. There is none yet: every operation runs on the host.

use crate::contract::Offload;
use lab_facade::{ObjId, Verdict, World};
use std::sync::Arc;

pub struct DeviceOffload;

impl DeviceOffload {
    pub fn new(_: &Arc<dyn World>) -> Self {
        DeviceOffload
    }
}

impl Offload for DeviceOffload {
    fn can_verify(&self) -> bool {
        false
    }

    fn verify(&self, _: &[(ObjId, &[u8])]) -> Option<Vec<Verdict>> {
        None
    }
}
