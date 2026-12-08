//! Plugins bundled with the app and copies of the same bundle in the data
//! folder (store installs, copies by hand): the plugin is listed once, from
//! the newest copy. A tiny plugin is compiled with the system C compiler;
//! skipped when no C compiler or LV2 headers are available.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)] // Tests: failing is their job
#![cfg(feature = "lv2")]

use pedalboard::plugins::bundled::MANIFEST;
use pedalboard::plugins::lv2_dir::RECEIPT;
use pedalboard::plugins::lv2_host::host_with_bundled;
use std::fs;
use std::path::{Path, PathBuf};

mod support;

const URI: &str = "urn:pedalboard:test:bundled";
const BUNDLE: &str = "or-test.lv2";

const SOURCE: &str = r#"
#include <stdlib.h>
#include <lv2/core/lv2.h>

typedef struct { const float* in; float* out; } Copy;

static LV2_Handle instantiate(const LV2_Descriptor* d, double rate, const char* path,
                              const LV2_Feature* const* features) {
    return calloc(1, sizeof(Copy));
}
static void connect_port(LV2_Handle h, uint32_t port, void* data) {
    Copy* c = (Copy*)h;
    if (port == 0) c->in = data; else c->out = data;
}
static void run(LV2_Handle h, uint32_t n) {
    Copy* c = (Copy*)h;
    for (uint32_t i = 0; i < n; i++) c->out[i] = c->in[i];
}
static void cleanup(LV2_Handle h) { free(h); }

static const LV2_Descriptor descriptor = {
    "urn:pedalboard:test:bundled", instantiate, connect_port, NULL, run, NULL, cleanup, NULL
};
LV2_SYMBOL_EXPORT const LV2_Descriptor* lv2_descriptor(uint32_t index) {
    return index == 0 ? &descriptor : NULL;
}
"#;

const MANIFEST_TTL: &str = r#"
@prefix lv2: <http://lv2plug.in/ns/lv2core#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
<urn:pedalboard:test:bundled> a lv2:Plugin ;
    lv2:binary <bundled.so> ;
    rdfs:seeAlso <bundled.ttl> .
"#;

/// The plugin's description, named after the copy and with its LV2 version
fn ttl(name: &str, minor: u32, micro: u32) -> String {
    format!(
        r#"
@prefix lv2: <http://lv2plug.in/ns/lv2core#> .
@prefix doap: <http://usefulinc.com/ns/doap#> .
<urn:pedalboard:test:bundled> a lv2:Plugin, lv2:UtilityPlugin ;
    doap:name "{name}" ;
    lv2:minorVersion {minor} ;
    lv2:microVersion {micro} ;
    lv2:port [
        a lv2:InputPort, lv2:AudioPort ; lv2:index 0 ; lv2:symbol "in" ; lv2:name "In"
    ] , [
        a lv2:OutputPort, lv2:AudioPort ; lv2:index 1 ; lv2:symbol "out" ; lv2:name "Out"
    ] .
"#
    )
}

/// A copy of the compiled bundle in `dir`, described by `ttl`
fn copy(built: &Path, dir: &Path, ttl: &str) -> PathBuf {
    let bundle = dir.join(BUNDLE);
    fs::create_dir_all(&bundle).unwrap();
    let from = built.join("bundled.lv2");
    fs::copy(from.join("bundled.so"), bundle.join("bundled.so")).unwrap();
    fs::copy(from.join("manifest.ttl"), bundle.join("manifest.ttl")).unwrap();
    fs::write(bundle.join("bundled.ttl"), ttl).unwrap();
    bundle
}

/// The name of the plugin the host lists, after checking it is listed once
fn listed(data: &Path, app: &Path) -> String {
    let host = host_with_bundled(&support::lv2_path(data), data, app);
    let scanner = host.scanner();
    let found: Vec<_> = scanner
        .plugins()
        .values()
        .filter(|p| p.uri == URI)
        .collect();
    assert_eq!(found.len(), 1, "listed once");
    found[0].name.clone()
}

struct Case {
    /// The bundled copy's LV2 version
    bundled: (u32, u32),
    /// The data folder's copy: LV2 version, and the store receipt's package version (None: by hand)
    data: Option<((u32, u32), Option<&'static str>)>,
    wins: &'static str,
}

#[test]
fn newest_copy_wins() {
    let Some(built) = support::build_bundle("bundled", SOURCE, MANIFEST_TTL, "") else {
        eprintln!("skipped: cannot compile a test LV2 plugin here");
        return;
    };
    let cases = [
        // Only the app's
        Case {
            bundled: (2, 0),
            data: None,
            wins: "app",
        },
        // Same plugin version: the package versions decide
        Case {
            bundled: (2, 0),
            data: Some(((2, 0), Some("0.2.0"))),
            wins: "app",
        },
        Case {
            bundled: (2, 0),
            data: Some(((2, 0), Some("0.3.0"))),
            wins: "app",
        },
        Case {
            bundled: (2, 0),
            data: Some(((2, 0), Some("0.4.0"))),
            wins: "data",
        },
        // A newer plugin version wins whatever the package says
        Case {
            bundled: (2, 0),
            data: Some(((2, 2), Some("0.2.0"))),
            wins: "data",
        },
        Case {
            bundled: (4, 0),
            data: Some(((2, 0), Some("0.4.0"))),
            wins: "app",
        },
        // Copied by hand: the owner's choice wins a tie
        Case {
            bundled: (2, 0),
            data: Some(((2, 0), None)),
            wins: "data",
        },
    ];
    for (i, case) in cases.iter().enumerate() {
        let root =
            std::env::temp_dir().join(format!("pedalboard-bundled-{}", uuid::Uuid::new_v4()));
        let (app, data) = (root.join("app/lv2"), root.join("data/lv2"));
        fs::create_dir_all(&data).unwrap();
        copy(&built, &app, &ttl("app", case.bundled.0, case.bundled.1));
        fs::write(
            app.join(MANIFEST),
            format!(
                r#"[{{"package": "openrig-test", "version": "0.3.0", "bundles": ["{BUNDLE}"]}}]"#
            ),
        )
        .unwrap();
        if let Some(((minor, micro), receipt)) = case.data {
            let bundle = copy(&built, &data, &ttl("data", minor, micro));
            if let Some(version) = receipt {
                fs::write(
                    bundle.join(RECEIPT),
                    format!(r#"{{"package": "openrig-test", "version": "{version}"}}"#),
                )
                .unwrap();
            }
        }
        assert_eq!(listed(&data, &app), case.wins, "case {i}");
        fs::remove_dir_all(root).unwrap();
    }
    fs::remove_dir_all(built).unwrap();
}
