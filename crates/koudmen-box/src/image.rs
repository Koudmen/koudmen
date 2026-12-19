//! Images OCI : tirage depuis un registre (Docker Hub, GHCR, Harbor…), extraction des couches
//! en un système de fichiers racine, gardé en cache et partagé en lecture seule par les
//! conteneurs.
//!
//! ponytail: couches aplaties dans un seul dossier par image (pas d'overlay) ; les conteneurs
//! écrivent dans des tmpfs et des dossiers montés. Un overlay rootless quand un service devra
//! écrire partout dans son image.

use std::fs;
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};

use oci_client::client::{ClientConfig, ImageLayer};
use oci_client::manifest::{
    IMAGE_DOCKER_LAYER_GZIP_MEDIA_TYPE, IMAGE_DOCKER_LAYER_TAR_MEDIA_TYPE,
    IMAGE_LAYER_GZIP_MEDIA_TYPE, IMAGE_LAYER_MEDIA_TYPE, ImageIndexEntry,
};
use oci_client::secrets::RegistryAuth;
use oci_client::{Client, Reference};
use oci_spec::image::{Arch, Os};
use serde::{Deserialize, Serialize};

/// Ce que l'image dit de son lancement.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageConfig {
    pub entrypoint: Vec<String>,
    pub cmd: Vec<String>,
    pub env: Vec<String>,
    pub workdir: String,
    pub user: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Image {
    pub reference: String,
    pub rootfs: PathBuf,
    pub config: ImageConfig,
}

/// Images en cache : `<racine>/<référence>/rootfs` et `image.json`.
pub struct ImageStore {
    root: PathBuf,
    /// Un tirage à la fois : deux sessions qui démarrent ensemble ne doivent pas extraire la
    /// même image dans le même dossier.
    // ponytail: verrou global ; un verrou par image si des tirages différents doivent paralléliser.
    pulling: tokio::sync::Mutex<()>,
}

/// Nom de dossier sûr pour une référence d'image.
fn key(reference: &str) -> String {
    reference
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '.' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// Toujours Linux (WSL2, CI, VM) à l'architecture courante, quelle que soit la machine.
fn linux_resolver(manifests: &[ImageIndexEntry]) -> Option<String> {
    manifests
        .iter()
        .find(|m| {
            m.platform
                .as_ref()
                .is_some_and(|p| p.os == Os::Linux && p.architecture == Arch::default())
        })
        .map(|m| m.digest.clone())
}

/// Lit la configuration d'exécution dans le JSON de configuration de l'image.
pub fn parse_config(json: &[u8]) -> ImageConfig {
    let v: serde_json::Value = serde_json::from_slice(json).unwrap_or_default();
    let c = &v["config"];
    let list = |k: &str| {
        c[k].as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default()
    };
    let s = |k: &str| c[k].as_str().unwrap_or("").to_owned();
    ImageConfig {
        entrypoint: list("Entrypoint"),
        cmd: list("Cmd"),
        env: list("Env"),
        workdir: s("WorkingDir"),
        user: s("User"),
    }
}

impl ImageStore {
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            pulling: tokio::sync::Mutex::new(()),
        }
    }

    pub fn cached(&self, reference: &str) -> Option<Image> {
        let json = fs::read(self.root.join(key(reference)).join("image.json")).ok()?;
        serde_json::from_slice(&json).ok()
    }

    /// Images en cache.
    pub fn list(&self) -> Vec<Image> {
        let Ok(dirs) = fs::read_dir(&self.root) else {
            return Vec::new();
        };
        dirs.flatten()
            .filter_map(|d| fs::read(d.path().join("image.json")).ok())
            .filter_map(|j| serde_json::from_slice(&j).ok())
            .collect()
    }

    /// Renvoie l'image, tirée et extraite au premier usage.
    pub async fn pull(&self, reference: &str) -> Result<Image, String> {
        if let Some(image) = self.cached(reference) {
            return Ok(image);
        }
        let _guard = self.pulling.lock().await;
        // Tirée pendant qu'on attendait le verrou ?
        if let Some(image) = self.cached(reference) {
            return Ok(image);
        }
        let parsed: Reference = reference
            .parse()
            .map_err(|e| format!("image « {reference} » : {e}"))?;
        let client = Client::new(ClientConfig {
            platform_resolver: Some(Box::new(linux_resolver)),
            ..Default::default()
        });
        let data = client
            .pull(
                &parsed,
                &RegistryAuth::Anonymous,
                vec![
                    IMAGE_LAYER_MEDIA_TYPE,
                    IMAGE_LAYER_GZIP_MEDIA_TYPE,
                    IMAGE_DOCKER_LAYER_TAR_MEDIA_TYPE,
                    IMAGE_DOCKER_LAYER_GZIP_MEDIA_TYPE,
                ],
            )
            .await
            .map_err(|e| format!("tirage de {reference} : {e}"))?;
        let config = parse_config(&data.config.data);
        // `oci-client` rend les couches dans l'ordre d'arrivée (téléchargements parallèles) :
        // on rétablit celui du manifeste, sans quoi une couche de base écrase les suivantes.
        let order: Vec<String> = data
            .manifest
            .as_ref()
            .map(|m| m.layers.iter().map(|l| l.digest.clone()).collect())
            .ok_or("manifeste absent")?;
        let mut layers = data.layers;
        let digests: Vec<String> = layers.iter().map(|l| l.sha256_digest()).collect();
        let mut ordered = Vec::with_capacity(order.len());
        for want in &order {
            let i = digests
                .iter()
                .position(|d| d == want)
                .ok_or_else(|| format!("couche {want} manquante dans {reference}"))?;
            ordered.push(std::mem::replace(
                &mut layers[i],
                ImageLayer::new(Vec::new(), String::new(), None),
            ));
        }
        let dir = self.root.join(key(reference));
        let (root, layers, reference) = (dir.clone(), ordered, reference.to_owned());
        tokio::task::spawn_blocking(move || -> Result<Image, String> {
            let tmp = root.with_extension("tmp");
            let _ = fs::remove_dir_all(&tmp);
            let rootfs = tmp.join("rootfs");
            fs::create_dir_all(&rootfs).map_err(|e| e.to_string())?;
            for layer in &layers {
                apply_layer(&rootfs, layer).map_err(|e| format!("couche de {reference} : {e}"))?;
            }
            let image = Image {
                reference: reference.clone(),
                rootfs: root.join("rootfs"),
                config,
            };
            let json = serde_json::to_vec_pretty(&image).map_err(|e| e.to_string())?;
            fs::write(tmp.join("image.json"), json).map_err(|e| e.to_string())?;
            let _ = fs::remove_dir_all(&root);
            fs::rename(&tmp, &root).map_err(|e| e.to_string())?;
            Ok(image)
        })
        .await
        .map_err(|e| e.to_string())?
    }
}

fn apply_layer(rootfs: &Path, layer: &ImageLayer) -> io::Result<()> {
    let bytes: &[u8] = &layer.data;
    if layer.media_type.ends_with("gzip") {
        apply_tar(rootfs, flate2::read::GzDecoder::new(bytes))
    } else {
        apply_tar(rootfs, bytes)
    }
}

/// Chemin relatif sûr (pas de `..`, pas de racine) d'une entrée d'archive.
fn safe_relative(path: &Path) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::Normal(p) => out.push(p),
            Component::CurDir => {}
            _ => return None,
        }
    }
    (!out.as_os_str().is_empty()).then_some(out)
}

fn remove(path: &Path) {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => drop(fs::remove_dir_all(path)),
        Ok(_) => drop(fs::remove_file(path)),
        Err(_) => {}
    }
}

/// Applique une couche (tar) sur `rootfs`, « whiteouts » compris :
/// `.wh.<nom>` supprime `<nom>`, `.wh..wh..opq` vide le dossier.
pub fn apply_tar(rootfs: &Path, reader: impl Read) -> io::Result<()> {
    let mut archive = tar::Archive::new(reader);
    archive.set_overwrite(true);
    archive.set_preserve_permissions(true);
    archive.set_unpack_xattrs(false);
    for entry in archive.entries()? {
        let mut entry = entry?;
        let Some(rel) = safe_relative(&entry.path()?) else {
            continue;
        };
        let name = rel.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let parent = rel
            .parent()
            .map(|p| rootfs.join(p))
            .unwrap_or(rootfs.to_path_buf());
        if name == ".wh..wh..opq" {
            if let Ok(children) = fs::read_dir(&parent) {
                for c in children.flatten() {
                    remove(&c.path());
                }
            }
            continue;
        }
        if let Some(hidden) = name.strip_prefix(".wh.") {
            remove(&parent.join(hidden));
            continue;
        }
        use tar::EntryType::*;
        match entry.header().entry_type() {
            // Périphériques et FIFO : impossibles sans root, et inutiles (/dev est monté).
            Char | Block | Fifo => continue,
            _ => {}
        }
        let target = rootfs.join(&rel);
        // Une couche peut remplacer un dossier par un fichier, ou l'inverse.
        if let Ok(old) = fs::symlink_metadata(&target)
            && (old.is_dir() != entry.header().entry_type().is_dir()
                || old.file_type().is_symlink())
        {
            remove(&target);
        }
        fs::create_dir_all(&parent)?;
        entry.unpack_in(rootfs)?;
        // Tout doit rester lisible et modifiable par son propriétaire (l'utilisateur hôte).
        #[cfg(unix)]
        if let Ok(m) = fs::symlink_metadata(&target)
            && !m.file_type().is_symlink()
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = m.permissions().mode();
            let wanted = mode | if m.is_dir() { 0o700 } else { 0o600 };
            if wanted != mode {
                let _ = fs::set_permissions(&target, fs::Permissions::from_mode(wanted));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layer(entries: &[(&str, Option<&str>)]) -> Vec<u8> {
        let mut b = tar::Builder::new(Vec::new());
        for (path, content) in entries {
            let mut h = tar::Header::new_gnu();
            match content {
                Some(c) => {
                    h.set_entry_type(tar::EntryType::Regular);
                    h.set_size(c.len() as u64);
                    h.set_mode(0o644);
                    b.append_data(&mut h, path, c.as_bytes()).expect("fichier");
                }
                None => {
                    h.set_entry_type(tar::EntryType::Directory);
                    h.set_size(0);
                    h.set_mode(0o755);
                    b.append_data(&mut h, path, &[][..]).expect("dossier");
                }
            }
        }
        b.into_inner().expect("tar")
    }

    #[test]
    fn layers_stack_with_whiteouts() {
        let root = std::env::temp_dir().join(format!("koudmen-box-layers-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("dossier");
        apply_tar(
            &root,
            &layer(&[
                ("etc/", None),
                ("etc/a.conf", Some("a")),
                ("etc/b.conf", Some("b")),
                ("var/cache/", None),
                ("var/cache/x", Some("x")),
            ])[..],
        )
        .expect("couche 1");
        apply_tar(
            &root,
            &layer(&[
                ("etc/.wh.a.conf", Some("")),
                ("etc/b.conf", Some("B")),
                ("var/cache/.wh..wh..opq", Some("")),
                ("var/cache/y", Some("y")),
            ])[..],
        )
        .expect("couche 2");
        assert!(!root.join("etc/a.conf").exists(), "supprimé par .wh.");
        assert_eq!(fs::read_to_string(root.join("etc/b.conf")).expect("b"), "B");
        assert!(!root.join("var/cache/x").exists(), "dossier opaque");
        assert!(root.join("var/cache/y").exists());
        assert!(!root.join("etc/.wh.a.conf").exists());
    }

    #[test]
    fn unsafe_paths_are_skipped() {
        assert_eq!(safe_relative(Path::new("../evil")), None);
        assert_eq!(safe_relative(Path::new("/etc/passwd")), None);
        assert_eq!(
            safe_relative(Path::new("./etc/./x")),
            Some(PathBuf::from("etc/x"))
        );
    }

    #[test]
    fn reads_image_config() {
        let json = br#"{"config":{"Entrypoint":["docker-entrypoint.sh"],"Cmd":["postgres"],
            "Env":["PATH=/usr/bin","PGDATA=/var/lib/postgresql/data"],"WorkingDir":"/","User":""}}"#;
        let c = parse_config(json);
        assert_eq!(c.entrypoint, ["docker-entrypoint.sh"]);
        assert_eq!(c.cmd, ["postgres"]);
        assert_eq!(c.env.len(), 2);
        assert_eq!(
            key("ghcr.io/koudmen/dev-php:8.4"),
            "ghcr.io_koudmen_dev-php_8.4"
        );
    }

    /// Vrai tirage depuis Docker Hub : `cargo test -p koudmen-box -- --ignored`.
    #[tokio::test]
    #[ignore = "réseau"]
    async fn pulls_a_real_image() {
        let root = std::env::temp_dir().join(format!("koudmen-box-pull-{}", std::process::id()));
        let store = ImageStore::new(root);
        let image = store.pull("redis:7-alpine").await.expect("tirage");
        assert!(image.rootfs.join("usr/local/bin/redis-server").exists());
        assert!(image.config.cmd.contains(&"redis-server".to_owned()));
        assert_eq!(store.cached("redis:7-alpine"), Some(image));
    }
}
