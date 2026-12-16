use super::*;
use std::cell::RefCell;

struct Provider {
    image_available: bool,
    registered: bool,
    calls: RefCell<Vec<String>>,
}

impl ServerCreator for Provider {
    async fn get_latest_debian_image(&self, _: &str, size: &str) -> Result<String> {
        self.calls.borrow_mut().push(format!("image {size}"));
        if self.image_available {
            Ok("debian".into())
        } else {
            Err(ServerError::CloudProvider("no image".into()))
        }
    }
    async fn register_ssh_key(&self, _: &str, _: &str, public: &str) -> Result<SshKeyRef> {
        self.calls.borrow_mut().push(format!("register {public}"));
        Ok(SshKeyRef {
            create_value: "authorized".into(),
            registered_id: self.registered.then(|| "id".into()),
        })
    }
    async fn create_server(&self, params: CreateServerParams) -> Result<ProviderServerInfo> {
        self.calls.borrow_mut().push(format!(
            "create {} {}",
            params.image,
            params.ssh_key_ref.unwrap()
        ));
        Err(ServerError::CloudProvider("quota".into()))
    }
    async fn delete_ssh_key(&self, _: &str, id: &str) -> Result<()> {
        self.calls.borrow_mut().push(format!("delete {id}"));
        Ok(())
    }
}

async fn failed_creation(image_available: bool, registered: bool) -> Vec<String> {
    let provider = Provider {
        image_available,
        registered,
        calls: RefCell::default(),
    };
    let params = AddProviderServerParams {
        name: "web".into(),
        region_slug: "one".into(),
        size_slug: "small".into(),
        integration_id: "test".into(),
        tunnel: None,
    };
    let err = create(&provider, "token", &params, "bootstrap")
        .await
        .unwrap_err();
    let expected = if image_available { "quota" } else { "no image" };
    assert!(matches!(err,ServerError::CloudProvider(ref reason) if reason==expected));
    provider.calls.into_inner()
}

#[tokio::test]
async fn unavailable_image_never_registers_a_provider_key() {
    assert_eq!(failed_creation(false, true).await, ["image small"]);
}

#[tokio::test]
async fn failed_creation_reclaims_only_a_registered_key() {
    let mut expected = vec![
        "image small",
        "register bootstrap",
        "create debian authorized",
    ];
    assert_eq!(failed_creation(true, false).await, expected);
    expected.push("delete id");
    assert_eq!(failed_creation(true, true).await, expected);
}
