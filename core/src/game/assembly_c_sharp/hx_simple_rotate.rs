//! C# `HxSimpleRotate : MonoBehaviour`: `transform.Rotate(RotateSpeed * Time.deltaTime, Space.Self)` every frame.

use crate::engine::Gc;
use crate::engine::Vec3;
use crate::engine::assets::{LoadCtx, LoadFields, Value};
use crate::engine::scene::{Base, Component, MSG_UPDATE};

#[derive(Clone, Default)]
pub struct HxSimpleRotate {
    pub base: Base,
    pub rotate_speed: Vec3,
}

impl Component for HxSimpleRotate {
    crate::component_base!(HxSimpleRotate, MSG_UPDATE);
    fn update(self: Gc<Self>) {
        let mut t = self.base.transform();
        t.rotate_euler(self.rotate_speed * crate::engine::time::delta_time());
    }
    fn clone_box(&self) -> Option<Box<dyn Component>> {
        let mut c = self.clone();
        c.base = Base::default();
        c.base.enabled = self.base.enabled;
        Some(Box::new(c))
    }
}

impl LoadFields for HxSimpleRotate {
    fn load_fields(self: &Gc<Self>, f: &Value, _cx: &LoadCtx) {
        if f.has("RotateSpeed") { self.m().rotate_speed = f.get("RotateSpeed").vec3(); }
    }
}
