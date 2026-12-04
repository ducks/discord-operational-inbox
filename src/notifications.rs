// Carries only tenant identifiers; never message content or cross-tenant item data.
#[derive(Clone)]
pub struct Notifications(pub tokio::sync::broadcast::Sender<String>);
impl Default for Notifications {
    fn default() -> Self {
        Self(tokio::sync::broadcast::channel(128).0)
    }
}
impl Notifications {
    pub fn changed(&self, tenant: &str) {
        let _ = self.0.send(tenant.into());
    }
}
