use std::fs;
use std::path::{Path, PathBuf};

use serde_yaml::Value;

fn collect_yaml_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).expect("read deploy dir") {
        let entry = entry.expect("dir entry");
        let path = entry.path();
        if path.is_dir() {
            collect_yaml_files(&path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("yaml") {
            out.push(path);
        }
    }
}

#[test]
fn all_kubernetes_yaml_manifests_parse_cleanly() {
    let mut files = Vec::new();
    collect_yaml_files(Path::new("deploy/kubernetes"), &mut files);
    assert_eq!(files.len(), 13, "expected 13 Kustomize/manifest YAML files");

    for path in files {
        let raw = fs::read_to_string(&path).expect("read yaml file");
        let doc: Value = serde_yaml::from_str(&raw)
            .unwrap_or_else(|err| panic!("failed to parse {}: {err}", path.display()));
        assert!(
            doc.is_mapping(),
            "{} must be a YAML mapping",
            path.display()
        );
    }
}

#[test]
fn rbac_manifests_enforce_least_privilege_services_only() {
    let rbac_files = [
        "deploy/kubernetes/rbac/cluster-wide/clusterrole.yaml",
        "deploy/kubernetes/rbac/namespaced/role.yaml",
    ];

    for path in rbac_files {
        let raw = fs::read_to_string(path).expect("read rbac file");
        let doc: Value = serde_yaml::from_str(&raw).expect("parse rbac yaml");
        let rules = doc["rules"].as_sequence().expect("rules sequence");
        assert_eq!(rules.len(), 1, "{path} should contain exactly one rule");

        let api_groups = rules[0]["apiGroups"].as_sequence().unwrap();
        assert_eq!(api_groups, &[Value::String(String::new())]);

        let resources = rules[0]["resources"].as_sequence().unwrap();
        assert_eq!(resources, &[Value::String("services".to_owned())]);

        let verbs: Vec<&str> = rules[0]["verbs"]
            .as_sequence()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        for expected in ["get", "list", "watch", "patch", "update"] {
            assert!(verbs.contains(&expected), "{path} missing verb {expected}");
        }
        assert!(!verbs.contains(&"*"));
    }
}

#[test]
fn deployment_manifest_enforces_hardened_security_context_and_probes() {
    let raw =
        fs::read_to_string("deploy/kubernetes/base/deployment.yaml").expect("read deployment");
    let doc: Value = serde_yaml::from_str(&raw).expect("parse deployment yaml");

    let pod_spec = &doc["spec"]["template"]["spec"];
    assert_eq!(
        pod_spec["securityContext"]["runAsNonRoot"],
        Value::Bool(true)
    );

    let container = &pod_spec["containers"][0];
    let sc = &container["securityContext"];
    assert_eq!(sc["allowPrivilegeEscalation"], Value::Bool(false));
    assert_eq!(sc["readOnlyRootFilesystem"], Value::Bool(true));

    let drops = sc["capabilities"]["drop"].as_sequence().unwrap();
    assert!(drops.contains(&Value::String("ALL".to_owned())));

    assert_eq!(
        container["livenessProbe"]["httpGet"]["path"],
        Value::String("/healthz".to_owned())
    );
    assert_eq!(
        container["readinessProbe"]["httpGet"]["path"],
        Value::String("/readyz".to_owned())
    );
}

#[test]
fn dockerfile_uses_multistage_build_and_non_root_user() {
    let dockerfile = fs::read_to_string("Dockerfile").expect("read Dockerfile");
    let from_count = dockerfile
        .lines()
        .filter(|line| line.trim_start().starts_with("FROM "))
        .count();
    assert!(from_count >= 2, "Dockerfile must use multi-stage build");
    assert!(dockerfile.contains("USER 65532:65532"));
    assert!(dockerfile.contains("EXPOSE 8080"));
    assert!(dockerfile.contains("cargo build --release --locked"));
}
