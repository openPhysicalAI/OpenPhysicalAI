use crate::locales::zh_cn;
use chrono::{Duration, Utc};
use serde_json::{Value, json};

pub fn centers() -> Vec<Value> {
    vec![
        json!({"id":"data","name":"Data Center","shortName":"Data","icon":"DB","color":"#2563eb","description":"Manage object storage, real and synthetic datasets, episodes, quality and processing lineage","objectType":"DatasetVersion","actionLabel":"New dataset","assistantName":"Data Assistant","assistantIntro":"Inspect data, check quality, identify embodiments and scenes, and document findings."}),
        json!({"id":"asset","name":"Asset Center","shortName":"Assets","icon":"3D","color":"#7c3aed","description":"Manage robots, sensors, scenes, objects and assets in USD, URDF, 3DGS and other formats","objectType":"AssetVersion","actionLabel":"Register asset","assistantName":"Asset Assistant","assistantIntro":"Inspect asset structure, dependencies and physics properties, and advise on simulator compatibility."}),
        json!({"id":"scenario","name":"Scene Center","shortName":"Scene","icon":"SC","color":"#059669","description":"Assemble assets into scenes and tasks for simulation, training and evaluation","objectType":"ScenarioVersion","actionLabel":"Create scene","assistantName":"Scene Assistant","assistantIntro":"Assemble assets, routes and task rules; check collisions, reachability, rewards and termination conditions."}),
        json!({"id":"simulation","name":"Simulation Center","shortName":"Simulation","icon":"SIM","color":"#ea580c","description":"Run digital twins, batch simulations and synthetic data generation","objectType":"SimulationDefinition","actionLabel":"New simulation","assistantName":"Simulation Assistant","assistantIntro":"Configure simulators, parallelism and outputs; diagnose execution and real-to-sim issues."}),
        json!({"id":"training","name":"Training Center","shortName":"Training","icon":"RL","color":"#0f766e","description":"Manage RL, IL, offline RL and VLA definitions, experiments and policy versions","objectType":"TrainingDefinition","actionLabel":"New training definition","assistantName":"Training Assistant","assistantIntro":"Plan experiments and resources, monitor metrics, and compare checkpoints and candidate policies."}),
        json!({"id":"evaluation","name":"Evaluation Center","shortName":"Evaluation","icon":"EV","color":"#e11d48","description":"Evaluate benchmarks, robustness and regressions, and manage policy acceptance","objectType":"EvaluationDefinition","actionLabel":"New evaluation protocol","assistantName":"Evaluation Assistant","assistantIntro":"Design evaluation coverage, group failure cases, and propose data or scene improvements."}),
        json!({"id":"resource","name":"Resource Center","shortName":"Resources","icon":"GPU","color":"#d97706","description":"Manage computing, storage, quotas, appointments and costs","objectType":"ResourceCenter","actionLabel":"Add compute resource","assistantName":"Resource Assistant","assistantIntro":"Check the computation and storage resource access conditions, match mission specifications, and analyse capacity, failure and cost."}),
    ]
}

pub fn center(id: &str) -> Option<Value> {
    centers().into_iter().find(|entry| entry["id"] == id)
}

pub fn pipeline() -> Vec<Value> {
    vec![
        json!({"id":"asset","label":"Asset versions"}),
        json!({"id":"scenario","label":"Scene versions"}),
        json!({"id":"simulation","label":"Simulation runs"}),
        json!({"id":"data","label":"Dataset versions"}),
        json!({"id":"training","label":"Training experiments"}),
        json!({"id":"evaluation","label":"Policy evaluations"}),
    ]
}

pub fn data_pipeline_templates() -> Vec<Value> {
    vec![
        json!({
            "id":"normalize-rlds","name":"RLDS Standardization","description":"Validates the Episode structure, harmonizes the time axis and converts it to RLDS.",
            "steps":["Schema Verify","TimeSync","RLDS Conversion","Output integrity check"]
        }),
        json!({
            "id":"quality-filter","name":"Data quality filter","description":"Checking anomalies, weighting them and filtering Episode by quality rules.",
            "steps":["Anomalous detection","Repeat Episode Recognition","Quality rating","Rule Filter"]
        }),
        json!({
            "id":"multimodal-align","name":"Multi-modular time sequence alignment","description":"Aligning multiple-road data such as RGB, depth, cloud, status and movement.",
            "steps":["Timetamp Parsing","Sensor clock alignment","Frame Deficiencies","Alignment quality reports"]
        }),
        json!({
            "id":"train-val-split","name":"Training validation set split","description":"Generates removable training, validation and testing divisions in Episode units.",
            "steps":["Episode Layer","Random Feed Lock","Split Data Set","Distribution consistency check"]
        }),
        json!({
            "id":"model-inference","name":"Visual model reasoning","description":"Run a locked version of the visual model on video or image data and include structured predictions in derived data sets.",
            "executionMode":"container_model_inference","requiresGpu":true,
            "steps":["Read video and camera metadata","Model environment and weight verification","Frame-by-scenario reasoning","Projection aligned to time stamp","Registration of qualitative sampling and derived data sets"]
        }),
    ]
}

/// Refresh only fields changed by the editor. Preserve custom evidence, indexes
/// and reader extensions; a metadata edit is not a new content inspection.
pub fn refresh_dataset_profile(previous: &Value, item: Value) -> Value {
    let mut item = normalize_dataset_metadata(item);
    for (field, parent, child) in [
        ("sourceUri", "source", "uri"),
        ("sampleUnit", "organization", "sampleUnit"),
        ("howToRead", "readerSpec", "instructions"),
    ] {
        if item[field] != previous[field] {
            if !item["profile"][parent].is_object() {
                item["profile"][parent] = json!({});
            }
            item["profile"][parent][child] = item[field].clone();
        }
    }
    if item["detail"] != previous["detail"] {
        item["profile"]["summary"] = item["detail"].clone();
    }
    if item["channels"] != previous["channels"] {
        item["profile"]["modalities"] = item["channels"].clone();
    }
    if [
        "sourceUri",
        "nativeFormat",
        "howToRead",
        "channels",
        "sampleUnit",
        "datasetClass",
    ]
    .iter()
    .any(|field| item[*field] != previous[*field])
    {
        // Keep the old evidence available, but never reuse its validation for
        // changed content. Explicitly invalidate the old reader binding too.
        if !item["profile"]["validation"].is_object() {
            item["profile"]["validation"] = json!({});
        }
        item["profile"]["validation"]["status"] = json!("not_validated");
        item["profile"]["validation"]["reason"] = json!("dataset_contract_changed");
        if !item["profile"]["readerSpec"].is_object() {
            item["profile"]["readerSpec"] = json!({});
        }
        item["profile"]["readerSpec"]["recipeStatus"] = json!("requires_revalidation");
        if item["sourceUri"] != previous["sourceUri"]
            || item["nativeFormat"] != previous["nativeFormat"]
        {
            item["profile"]["readerSpec"]["readers"] = json!([]);
            item["profile"]["indexesStale"] = json!(true);
        }
    }
    item
}

pub fn data_pipeline_template(id: &str) -> Option<Value> {
    data_pipeline_templates()
        .into_iter()
        .find(|entry| entry["id"] == id)
}

pub fn simulators() -> Vec<Value> {
    let mut engines = crate::simulation::engines();
    engines.push(json!({"id":"gazebo","name":"Gazebo","kind":"robotics","managed":false,"status":"catalog_only",
        "capabilities":["sdf","urdf","ros2"],"implementedOperations":[],"plannedOperations":["physics_smoke"]}));
    engines
}

pub fn storage_providers() -> Vec<Value> {
    vec![
        json!({"id":"s3-compatible","name":"S3 Compatible","defaultRegion":"us-east-1","regions":[],"endpointPresets":[{"id":"custom","name":"Custom endpoint","template":""}],"addressingStyle":"path","signingProtocol":"aws-sigv4"}),
        json!({"id":"aws-s3","name":"AWS S3","defaultRegion":"us-east-1","regions":[{"id":"us-east-1","name":"US East (N. Virginia)"},{"id":"ap-southeast-1","name":"Asia Pacific (Singapore)"}],"endpointPresets":[{"id":"public","name":"AWS public endpoint","template":"https://s3.{region}.amazonaws.com"},{"id":"custom","name":"Custom endpoint","template":""}],"addressingStyle":"virtual_host","signingProtocol":"aws-sigv4"}),
        json!({"id":"minio","name":"MinIO","defaultRegion":"us-east-1","regions":[],"endpointPresets":[{"id":"local","name":"Local development (127.0.0.1:9000)","template":"http://127.0.0.1:9000"},{"id":"custom","name":"Custom endpoint","template":""}],"addressingStyle":"path","signingProtocol":"aws-sigv4"}),
        json!({"id":"aliyun-oss","name":"Alibaba Cloud OSS"}),
        json!({"id":"huawei-obs","name":"Huawei Cloud OBS"}),
        json!({"id":"tencent-cos","name":"Tencent Cloud COS"}),
    ]
}

pub fn open_dataset_source() -> Value {
    json!({
        "id":"open-x-embodiment","name":"Open X-Embodiment",
        "description":"Open robotic learning data sets in RLDS Episode format, compiled and unified by multiple robotic laboratories.",
        "sourceSite":"https://robotics-transformer-x.github.io/",
        "metadataPage":"https://docs.google.com/spreadsheets/d/1rPBD77tk60AEIGZrGSODwyyzs5FgCU9Uz3h-3_t2A9g/edit#gid=0",
        "access":"public","authRequired":false,"importMode":"external_reference"
    })
}

pub fn open_datasets() -> Vec<Value> {
    let rows = vec![
        (
            "oxe-fractal20220817-data",
            "RT-1 Robot Action",
            "fractal20220817_data",
            "Google Robot",
            "Mobile robots.",
            73499,
            111.06,
            "Desktop, kitchen and toy kitchen",
            "Capture, place and move kitchen objects",
            "Template Language Description",
            "brohan2022rt",
        ),
        (
            "oxe-kuka",
            "QT-Opt",
            "kuka",
            "Kuka iiwa",
            "One mechanical arm.",
            580392,
            778.02,
            "Desktops and Boxes",
            "Grab objects from the box",
            "No Language Embedded",
            "kalashnikov2018qt",
        ),
        (
            "oxe-bridge",
            "Berkeley Bridge",
            "bridge",
            "WidowX",
            "One mechanical arm.",
            25460,
            387.49,
            "Kitchen, desktop and family environment",
            "Reordering, cleaning, stacking, folding and closing drawers",
            "Natural language label",
            "walke2023bridgedata",
        ),
        (
            "oxe-taco-play",
            "Freiburg Franka Play",
            "taco_play",
            "Franka",
            "One mechanical arm.",
            3242,
            47.77,
            "Desktop",
            "Pumping interactive with stacks, drawers and slide door operations, buttons",
            "Template Language Description",
            "rosete2022tacorl",
        ),
        (
            "oxe-jaco-play",
            "USC Jaco Play",
            "jaco_play",
            "Jaco 2",
            "One mechanical arm.",
            976,
            9.24,
            "Desktop and Toy Kitchen",
            "Capture and Placement in Toy Kitchen",
            "Template Language Description",
            "dass2023jacoplay",
        ),
        (
            "oxe-berkeley-cable-routing",
            "Berkeley Cable Routing",
            "berkeley_cable_routing",
            "Franka",
            "One mechanical arm.",
            1482,
            4.67,
            "Desktop",
            "Put the cable through the table and tighten the button.",
            "No Language Embedded",
            "luo2023multistage",
        ),
        (
            "oxe-roboturk",
            "Roboturk",
            "roboturk",
            "Sawyer",
            "One mechanical arm.",
            2144,
            45.39,
            "Desktop",
            "Packing clothes, stacking bowls and looking for objects",
            "Template Language Description",
            "mandlekar2019scaling",
        ),
        (
            "oxe-nyu-vinn",
            "NYU VINN",
            "nyu_door_opening_surprising_effectiveness",
            "Hello Stretch",
            "Mobile robots.",
            435,
            7.12,
            "Kitchen and family environment",
            "Open different types of cabinet doors.",
            "No Language Embedded",
            "pari2021surprising",
        ),
    ];
    rows.into_iter().map(|(id,name,registered,robot,morphology,episodes,size,scene,task,language,citation)| json!({
        "id":id,"name":name,"registeredName":registered,"robot":robot,"morphology":morphology,"episodes":episodes,"sizeGb":size,
        "scene":scene,"task":task,"language":language,"citationKey":citation,"sourceId":"open-x-embodiment","sourceName":"Open X-Embodiment",
        "version":"oxe-v1",
        "format":"RLDS / TensorFlow Datasets","uri":format!("gs://gdm-robotics-open-x-embodiment/{registered}"),
        "docsUrl":format!("https://www.tensorflow.org/datasets/catalog/{registered}"),"sourceSite":"https://robotics-transformer-x.github.io/",
        "metadataPage":"https://docs.google.com/spreadsheets/d/1rPBD77tk60AEIGZrGSODwyyzs5FgCU9Uz3h-3_t2A9g/edit#gid=0",
        "authRequired":false,"access":"public","importMode":"external_reference","license":"Check and follow the licensing and reference requirements of the original data set before import"
    })).collect()
}

pub fn open_dataset(id: &str) -> Option<Value> {
    open_datasets().into_iter().find(|entry| entry["id"] == id)
}

pub fn normalize_dataset_metadata(mut item: Value) -> Value {
    if !item.is_object() {
        item = json!({});
    }
    let source_uri = item["sourceUri"]
        .as_str()
        .or_else(|| item["location"].as_str())
        .or_else(|| item["uri"].as_str())
        .or_else(|| {
            item.pointer("/provenance/sourceUri")
                .and_then(Value::as_str)
        })
        .unwrap_or("")
        .to_string();
    let format = item["nativeFormat"]
        .as_str()
        .or_else(|| item["format"].as_str())
        .unwrap_or_else(|| infer_format(item["detail"].as_str().unwrap_or_default()))
        .to_string();
    let reader_type = generic_reader(&format);
    let reader_strategy = if reader_type == "directory" {
        "assistant_generated"
    } else {
        "compose"
    };
    let channels = item["channels"].as_array().cloned().unwrap_or_else(|| {
        infer_modalities(item["detail"].as_str().unwrap_or_default())
            .into_iter()
            .map(Value::String)
            .collect()
    });
    let how_to_read = item["howToRead"].as_str().map(str::to_string).unwrap_or_else(|| {
        if reader_type == "directory" {
            "Read first/ schema or sample catalogues and Episode; generate Reader Recipe by data assistants, and then use the sandbox test for Pipeline.".into()
        } else {
            format!("Use platform-wide {reader_type} reader to read by Episode; pre-check schema, time stamp, coordinate, observation and action fields.")
        }
    });
    let docs: Vec<Value> = [
        item.pointer("/provenance/metadataPage")
            .and_then(Value::as_str),
        item["sourceSite"].as_str(),
        item["docsUrl"].as_str(),
    ]
    .into_iter()
    .flatten()
    .filter(|value| !value.is_empty())
    .map(|value| Value::String(value.to_string()))
    .collect();
    let sample_unit = item["sampleUnit"].as_str().unwrap_or("episode").to_string();
    let dataset_class = item["datasetClass"]
        .as_str()
        .unwrap_or("robot_episode")
        .to_string();
    let existing_profile = item
        .get("profile")
        .filter(|value| value.is_object())
        .cloned();
    let mut profile = existing_profile.unwrap_or_else(|| json!({
        "summary":item["detail"],
        "source":{"uri":source_uri.clone(),"type":source_kind(&source_uri),"access":item["access"].as_str().unwrap_or("controlled"),"managedMode":item["managedMode"].as_str().unwrap_or("metadata")},
        "organization":{"sampleUnit":sample_unit,"description":format!("Using {sample_unit} as the minimum processable unit, SQL does not expand the log sample breakdown.")},
        "modalities":channels.clone(),
        "semantics":{
            "observation":{"description":"Sensor observation, robotic state and mission context; specific fields are based on schema/manifest in object storage."},
            "action":{"description":"Robotic control or expert action; units, frequencies and coordinates must be confirmed before Pipeline is executed."},
            "timing":{"description":"Time stamp, sampling rate and multiple mode alignment are verified by Reader."},
            "frames":{"description":"The robotic base, sensor and world coordinate mapping require the authentication of the master body/situation asset."}
        },
        "readerSpec":{
            "strategy":reader_strategy,
            "readers":[{"type":reader_type,"source":source_uri.clone(),"role":"episode_source"}],
            "instructions":how_to_read,
            "recipeStatus":if reader_strategy == "compose" {"declared"} else {"draft_required"}
        },
        "indexes":{
            "manifestUri":item["manifestUri"],"schemaUri":item["schemaUri"],
            "sampleIndexUri":item["sampleIndexUri"],"previewRootUri":item["previewRootUri"]
        },
        "validation":{
            "status":"declared","sampleCount":0,
            "requiredChecks":["source_access","schema","episode_boundary","timestamp","observation_action","coordinate_frame"],
            "evidence":[]
        },
        "evidence":{"documentation":docs,"sampleEpisodeIds":[]}
    }));
    if profile
        .pointer("/readerSpec/strategy")
        .and_then(Value::as_str)
        == Some("agent_generated")
    {
        profile["readerSpec"]["strategy"] = json!("assistant_generated");
    }
    let lineage = item
        .get("provenance")
        .cloned()
        .unwrap_or_else(|| json!({"operation":"registered"}));
    let object = item
        .as_object_mut()
        .expect("dataset metadata must be an object");
    object
        .entry("datasetClass")
        .or_insert_with(|| json!(dataset_class));
    object
        .entry("nativeFormat")
        .or_insert_with(|| json!(format));
    object
        .entry("sourceUri")
        .or_insert_with(|| json!(source_uri));
    object
        .entry("sampleUnit")
        .or_insert_with(|| json!(sample_unit));
    object.entry("channels").or_insert_with(|| json!(channels));
    object.entry("tags").or_insert_with(|| json!([]));
    object.insert("profile".into(), profile);
    object.entry("lineage").or_insert(lineage);
    object.insert("metadataModel".into(), json!("dataset_version_v1"));
    object.insert(
        "sqlRecordModel".into(),
        json!("one_row_per_dataset_version"),
    );
    item
}

fn infer_format(detail: &str) -> &str {
    let value = detail.to_ascii_lowercase();
    if value.contains("rlds") {
        "RLDS"
    } else if value.contains("lerobot") {
        "LeRobot"
    } else if value.contains("mcap") {
        "MCAP"
    } else if value.contains("hdf5") || value.contains("h5") {
        "HDF5"
    } else if value.contains("parquet") {
        "Parquet"
    } else if value.contains("ros bag") || value.contains("rosbag") {
        "ROS Bag"
    } else if value.contains("video") || value.contains(zh_cn::VIDEO) {
        "Video"
    } else {
        "Unknown / mixed layout"
    }
}

fn generic_reader(format: &str) -> &'static str {
    let value = format.to_ascii_lowercase();
    if value.contains("rlds") || value.contains("tensorflow") {
        "rlds"
    } else if value.contains("lerobot") {
        "lerobot"
    } else if value.contains("mcap") {
        "mcap"
    } else if value.contains("ros bag") || value.contains("rosbag") {
        "rosbag2"
    } else if value.contains("hdf5") || value.contains("h5") {
        "hdf5"
    } else if value.contains("parquet") {
        "parquet"
    } else if value.contains("video") {
        "video"
    } else {
        "directory"
    }
}

fn infer_modalities(detail: &str) -> Vec<String> {
    let candidates = [
        "RGB",
        "Depth",
        "LiDAR",
        "PointCloud",
        "Video",
        "Audio",
        "State",
        "Action",
        "Joint",
    ];
    let lower = detail.to_ascii_lowercase();
    let values: Vec<String> = candidates
        .into_iter()
        .filter(|candidate| lower.contains(&candidate.to_ascii_lowercase()))
        .map(str::to_string)
        .collect();
    if values.is_empty() {
        vec!["State".into(), "Action".into()]
    } else {
        values
    }
}

fn source_kind(uri: &str) -> &'static str {
    if uri.starts_with("s3://") || uri.starts_with("gs://") || uri.starts_with("object://") {
        "object_storage"
    } else if uri.starts_with("http://") || uri.starts_with("https://") {
        "web"
    } else if uri.is_empty() {
        "unbound"
    } else {
        "filesystem_or_custom"
    }
}

pub fn seed_entities() -> Vec<(&'static str, &'static str, &'static str, Value)> {
    let now = Utc::now();
    let t = |minutes| (now - Duration::minutes(minutes)).to_rfc3339();
    vec![
        (
            "item",
            "data",
            "ds-warehouse",
            json!({"id":"ds-warehouse","name":"Indoor warehouse driving","version":"v12","status":zh_cn::STATUS_PUBLISHED,"detail":"86,420 Episodes · RGB / Depth / LiDAR","scope":"AMR-02 · Warehouse-A","updatedAt":t(10)}),
        ),
        (
            "item",
            "data",
            "ds-lowlight",
            json!({"id":"ds-lowlight","name":"Low light navigation synthesis set","version":"v3","status":zh_cn::STATUS_PENDING_REVIEW,"detail":"12,800 Episodes · Synthetic","scope":"AMR-02 · Indoor-Night","updatedAt":t(84)}),
        ),
        (
            "item",
            "data",
            "ds-arm",
            json!({"id":"ds-arm","name":"Arms-Screech Demonstration","version":"v5","status":zh_cn::STATUS_PROCESSING,"detail":"4,260 Episodes · RGB-D / Joint","scope":"DualArm-X · Sorting","updatedAt":t(132)}),
        ),
        (
            "item",
            "asset",
            "as-amr",
            json!({"id":"as-amr","name":"AMR-02 Robot","version":"v8","status":zh_cn::STATUS_PUBLISHED,"detail":"URDF + Mesh + Sensor Rig","scope":"Isaac Sim / MuJoCo","updatedAt":t(12)}),
        ),
        (
            "item",
            "asset",
            "as-warehouse",
            json!({"id":"as-warehouse","name":"Warehouse-A","version":"v4","status":zh_cn::STATUS_PENDING_REVIEW,"detail":"USD + 3DGS · 2.4 GB","scope":"Indoor Navigation","updatedAt":t(66)}),
        ),
        (
            "item",
            "asset",
            "as-camera",
            json!({"id":"as-camera","name":"Depth Camera Package","version":"v2","status":zh_cn::STATUS_PUBLISHED,"detail":"USD Sensor · RGB-D","scope":"AMR / DualArm","updatedAt":t(1440)}),
        ),
        (
            "item",
            "scenario",
            "sc-patrol",
            json!({"id":"sc-patrol","name":"Night inspection of warehouses","version":"v6","status":zh_cn::STATUS_PUBLISHED,"detail":"20 routes · Light randomization","scope":"AMR-02 / Isaac Sim","updatedAt":t(20)}),
        ),
        (
            "item",
            "scenario",
            "sc-obstacle",
            json!({"id":"sc-obstacle","name":"Dynamic asylum.","version":"v3","status":zh_cn::STATUS_VALIDATING,"detail":"Crowd + forklift randomization","scope":"AMR-02 / MuJoCo","updatedAt":t(180)}),
        ),
        (
            "item",
            "scenario",
            "sc-sort",
            json!({"id":"sc-sort","name":"I'll take both arms and boxes.","version":"v9","status":zh_cn::STATUS_PUBLISHED,"detail":"18 object classes","scope":"DualArm-X / Isaac Sim","updatedAt":t(1440)}),
        ),
        (
            "item",
            "simulation",
            "sim-night",
            json!({"id":"sim-night","name":"Night Car Generation","version":"RUN-3821","status":zh_cn::STATUS_RUNNING,"detail":"4,096 parallel envs · 67%","scope":"Isaac Sim / K8s-Sim","updatedAt":t(8)}),
        ),
        (
            "item",
            "simulation",
            "sim-replay",
            json!({"id":"sim-replay","name":"Replaying repository tracks","version":"RUN-3817","status":zh_cn::STATUS_COMPLETED,"detail":"64 envs · Digital Twin","scope":"Isaac Sim / L40S","updatedAt":t(60)}),
        ),
        (
            "item",
            "simulation",
            "sim-friction",
            json!({"id":"sim-friction","name":"Motion Randomization Test","version":"RUN-3804","status":zh_cn::STATUS_ALERT,"detail":"2,048 envs · 17 failures","scope":"MuJoCo / H100","updatedAt":t(240)}),
        ),
        (
            "item",
            "training",
            "tr-ppo",
            json!({"id":"tr-ppo","name":"AMR-PPO-v14","version":"EXP-2419","status":zh_cn::STATUS_RUNNING,"detail":"PPO · reward 0.83 · 61%","scope":"64 × H100","updatedAt":t(16)}),
        ),
        (
            "item",
            "training",
            "tr-bc",
            json!({"id":"tr-bc","name":"AMR-BC-v7","version":"EXP-2408","status":zh_cn::STATUS_COMPLETED,"detail":"Behavior Cloning · 240k steps","scope":"16 × H100","updatedAt":t(120)}),
        ),
        (
            "item",
            "training",
            "tr-arm",
            json!({"id":"tr-arm","name":"DualArm-PPO-v3","version":"EXP-2396","status":zh_cn::STATUS_ALERT,"detail":"Reward plateau detected","scope":"32 × H100","updatedAt":t(1440)}),
        ),
        (
            "item",
            "evaluation",
            "ev-admission",
            json!({"id":"ev-admission","name":"AMR-PPO-v14 Access","version":"EVAL-903","status":zh_cn::STATUS_RUNNING,"detail":"6 scenarios · 10 seeds","scope":"Success / Collision / SPL","updatedAt":t(12)}),
        ),
        (
            "item",
            "evaluation",
            "ev-lowlight",
            json!({"id":"ev-lowlight","name":"Low light and great retrogression","version":"EVAL-899","status":zh_cn::STATUS_NOT_PASSED,"detail":"Failure rate 18.4%","scope":"Indoor-Night","updatedAt":t(180)}),
        ),
        (
            "item",
            "evaluation",
            "ev-nav",
            json!({"id":"ev-nav","name":"Warehouse Navigation Benchmarks","version":"EVAL-887","status":zh_cn::STATUS_PASSED,"detail":"Success rate 94.1%","scope":"Warehouse Benchmark","updatedAt":t(1440)}),
        ),
        (
            "run",
            "simulation",
            "run-3821",
            json!({"id":"run-3821","type":"simulation","name":"Indoor night travel data generation","status":"running","progress":67,"resource":"K8s-Sim / 32 × L40S","createdAt":t(42),"fixed":true}),
        ),
        (
            "run",
            "training",
            "run-2419",
            json!({"id":"run-2419","type":"training","name":"AMR-PPO-v14","status":"running","progress":61,"resource":"K8s-Train / 64 × H100","createdAt":t(96),"fixed":true}),
        ),
        (
            "run",
            "evaluation",
            "run-899",
            json!({"id":"run-899","type":"evaluation","name":"Low light and great retrogression","status":"failed","progress":100,"resource":"K8s-Sim / 8 × L40S","createdAt":t(210),"fixed":true}),
        ),
        (
            "activity",
            "simulation",
            "ac-1",
            json!({"id":"ac-1","center":"simulation","title":"Night drive generation completed 67 per cent","tone":"running","createdAt":t(8)}),
        ),
        (
            "activity",
            "data",
            "ac-3",
            json!({"id":"ac-3","center":"data","title":"Low light navigation synthesis set v3 pending clearance","tone":"neutral","createdAt":t(84)}),
        ),
    ]
}
