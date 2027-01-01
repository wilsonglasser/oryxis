//! What a cloud VM gets from its provider: the ways to reach it, the
//! login name a new host starts with, and what the family is called.
//!
//! Every provider lists its VMs through the shared `DiscoveredEc2`, so
//! an AWS habit reaches the others unless the rule lives in one place.

use oryxis_core::models::cloud::TransportKind;
use oryxis_core::models::CloudProfile;

/// The login name on Amazon Linux, which Instance Connect assumes too.
const AWS_USER: &str = "ec2-user";

/// The provider of an account, or `None` when the account is gone.
pub(crate) fn provider_of(profiles: &[CloudProfile], profile_id: uuid::Uuid) -> Option<&str> {
    profiles.iter().find(|p| p.id == profile_id).map(|p| p.provider.as_str())
}

/// The transports a VM of `provider` can use. With the account gone
/// nothing says which they are, so all of them stay on offer.
pub(crate) fn transports(provider: Option<&str>) -> Vec<TransportKind> {
    match provider {
        Some("aws") | None => vec![
            TransportKind::Ssh,
            TransportKind::InstanceConnect,
            TransportKind::Ssm,
        ],
        Some("azure") => vec![TransportKind::Ssh, TransportKind::AzureBastion],
        Some(_) => vec![TransportKind::Ssh],
    }
}

/// `picked` when a VM of `provider` can use it, plain SSH otherwise. The
/// pick outlives the panel, and the next account may be another
/// provider's.
pub(crate) fn transport_or_ssh(provider: Option<&str>, picked: TransportKind) -> TransportKind {
    if transports(provider).contains(&picked) {
        picked
    } else {
        TransportKind::Ssh
    }
}

/// The username of an imported VM: the one discovery reports, else
/// `ec2-user` on AWS, where most images use it (Ubuntu or Bitnami need an
/// edit, a smaller hassle than an empty field). Elsewhere the host keeps
/// what it has, `None` for a new one, except an `ec2-user` that an older
/// version filled in. An account that is gone changes nothing.
pub(crate) fn username(
    provider: Option<&str>,
    discovered: Option<&str>,
    current: Option<&str>,
) -> Option<String> {
    match (discovered, provider) {
        (Some(name), _) => Some(name),
        (None, Some("aws")) => Some(AWS_USER),
        (None, Some(_)) => current.filter(|name| *name != AWS_USER),
        (None, None) => current,
    }
    .map(str::to_string)
}

/// The VM family's name in counts and section titles.
pub(crate) fn family_label(provider: Option<&str>) -> &'static str {
    match provider {
        Some("aws") => "EC2",
        _ => "Instances",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OTHERS: [&str; 3] = ["gcp", "aliyun", "tencent"];

    #[test]
    fn only_aws_offers_its_own_transports() {
        assert_eq!(transports(Some("aws")).len(), 3);
        assert_eq!(transports(None).len(), 3, "an account that is gone hides nothing");
        assert_eq!(
            transports(Some("azure")),
            vec![TransportKind::Ssh, TransportKind::AzureBastion]
        );
        for provider in OTHERS {
            assert_eq!(transports(Some(provider)), vec![TransportKind::Ssh], "{provider}");
        }
    }

    #[test]
    fn a_transport_picked_for_aws_does_not_reach_another_provider() {
        for picked in [TransportKind::Ssm, TransportKind::InstanceConnect] {
            assert_eq!(transport_or_ssh(Some("aws"), picked), picked);
            for provider in OTHERS {
                assert_eq!(transport_or_ssh(Some(provider), picked), TransportKind::Ssh, "{provider}");
            }
        }
    }

    #[test]
    fn ec2_user_is_the_fallback_on_aws_only() {
        assert_eq!(username(Some("aws"), None, None).as_deref(), Some("ec2-user"));
        assert_eq!(username(Some("aws"), Some("ubuntu"), None).as_deref(), Some("ubuntu"));
        for provider in OTHERS {
            assert_eq!(username(Some(provider), None, None), None, "{provider}");
            assert_eq!(username(Some(provider), Some("azureuser"), None).as_deref(), Some("azureuser"));
        }
    }

    #[test]
    fn a_refresh_drops_an_inherited_ec2_user_and_keeps_any_other_name() {
        assert_eq!(username(Some("azure"), None, Some("ec2-user")), None);
        assert_eq!(username(Some("azure"), None, Some("deploy")).as_deref(), Some("deploy"));
        assert_eq!(username(None, None, Some("ec2-user")).as_deref(), Some("ec2-user"));
        assert_eq!(
            username(Some("azure"), Some("azureuser"), Some("ec2-user")).as_deref(),
            Some("azureuser"),
        );
    }
}
