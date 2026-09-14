//! Simplified Chinese input vocabulary and legacy metadata status values.

pub(crate) const STATUS_ALERT: &str = "告警";
pub(crate) const STATUS_AWAITING_PROBE: &str = "待探测";
pub(crate) const STATUS_AWAITING_TRAINING: &str = "等待训练";
pub(crate) const STATUS_CANCELLED: &str = "已取消";
pub(crate) const STATUS_CAPTURE_CANCELLED: &str = "生成已取消";
pub(crate) const STATUS_CATALOG_REGISTERED: &str = "目录已登记";
pub(crate) const STATUS_COMPLETED: &str = "已完成";
pub(crate) const STATUS_CREDENTIAL_REF_UNRESOLVED: &str = "凭证待解析";
pub(crate) const STATUS_DRAFT: &str = "草稿";
pub(crate) const STATUS_HEALTHY: &str = "健康";
pub(crate) const STATUS_MANAGED: &str = "已纳管";
pub(crate) const STATUS_NOT_PASSED: &str = "未通过";
pub(crate) const STATUS_PASSED: &str = "已通过";
pub(crate) const STATUS_PENDING_REVIEW: &str = "待审核";
pub(crate) const STATUS_PROCESSING: &str = "处理中";
pub(crate) const STATUS_PUBLISHED: &str = "已发布";
pub(crate) const STATUS_QUEUED: &str = "已排队";
pub(crate) const STATUS_RUNNING: &str = "运行中";
pub(crate) const STATUS_VALIDATING: &str = "验证中";

pub(crate) const ALIGN: &str = "对齐";
pub(crate) const ASSIGNMENT_CHARACTERS: &str = ":=：改为设成设置to";
pub(crate) const CAPTURE: &str = "采集";
pub(crate) const CARD_ATTRIBUTES: &str = "说明书属性";
pub(crate) const CATALOG_ATTRIBUTES: &str = "检索属性";
pub(crate) const CATALOG_SUMMARY: &str = "检索摘要";
pub(crate) const CHECK: &str = "检查";
pub(crate) const CLEAN: &str = "清洗";
pub(crate) const COMPLETE: &str = "补全";
pub(crate) const CONVERT: &str = "转换";
pub(crate) const CONVERT_TO: &str = "转换为";
pub(crate) const DATA_ACCESS: &str = "数据访问";
pub(crate) const DELETION_IMPACT: &str = "删除影响";
pub(crate) const DEVELOPER_MACHINE: &str = "开发机";
pub(crate) const DISK: &str = "磁盘";
pub(crate) const DOWNSTREAM: &str = "下游";
pub(crate) const ENVIRONMENT: &str = "环境";
pub(crate) const EXPORT: &str = "导出";
pub(crate) const EXTRACT: &str = "提取";
pub(crate) const FILL_IN: &str = "填写";
pub(crate) const FILTER: &str = "筛选";
pub(crate) const GENERATE: &str = "生成";
pub(crate) const HUMANOID: &str = "人形";
pub(crate) const IMITATION: &str = "模仿";
pub(crate) const IMPROVE: &str = "完善";
pub(crate) const INDOOR: &str = "室内";
pub(crate) const INFERENCE: &str = "推理";
pub(crate) const LATEST: &str = "最新";
pub(crate) const LINEAGE: &str = "血缘";
pub(crate) const NORMALIZE: &str = "标准化";
pub(crate) const OFFLINE_RL: &str = "离线强化";
pub(crate) const PATH: &str = "路径";
pub(crate) const PLAY: &str = "播放";
pub(crate) const PREVIEW: &str = "预览";
pub(crate) const PROCESS: &str = "处理";
pub(crate) const RANDOM_SEED: &str = "随机种子";
pub(crate) const REFERENCES: &str = "谁引用";
pub(crate) const ROBOT: &str = "机器人";
pub(crate) const RUNTIME: &str = "运行环境";
pub(crate) const SCENE: &str = "场景";
pub(crate) const SIMULATION: &str = "仿真";
pub(crate) const SMOKE: &str = "冒烟";
pub(crate) const SPLIT: &str = "拆分";
pub(crate) const STORAGE: &str = "存储";
pub(crate) const SUPPLEMENT: &str = "补充";
pub(crate) const TRAINING_SET: &str = "训练集";
pub(crate) const UPSTREAM: &str = "上游";
pub(crate) const VERIFY: &str = "验证";
pub(crate) const VERIFY_EXECUTION: &str = "执行验证";
pub(crate) const VIDEO: &str = "视频";
pub(crate) const VIEW_CLIP: &str = "查看片段";
pub(crate) const VIEW_VIDEO: &str = "查看视频";
pub(crate) const VISION_LANGUAGE: &str = "视觉语言";

pub(crate) const UNKNOWN: &str = "未知";
pub(crate) const TO_BE_CONFIRMED: &str = "待确认";
pub(crate) const TO_BE_IDENTIFIED: &str = "待识别";
pub(crate) const TO_BE_VERIFIED: &str = "待核验";
pub(crate) const UNCONFIRMED: &str = "未确认";
pub(crate) const NOT_FOUND: &str = "未发现";
pub(crate) const DOES_NOT_INCLUDE: &str = "不包含";
pub(crate) const ABSENT: &str = "没有";
pub(crate) const UNSUPPORTED: &str = "不支持";
pub(crate) const POSSIBLE: &str = "可能";
pub(crate) const GUESS: &str = "猜测";
pub(crate) const APPROXIMATELY: &str = "约";
pub(crate) const ABOUT: &str = "大约";
pub(crate) const MORE_THAN: &str = "超过";
pub(crate) const AT_LEAST: &str = "至少";
pub(crate) const LESS_THAN: &str = "不足";
pub(crate) const OVERVIEW: &str = "概述";
pub(crate) const SAMPLE_ORGANIZATION: &str = "样本组织";
pub(crate) const SAMPLE_UNIT: &str = "样本单位";
pub(crate) const NATIVE_FORMAT: &str = "原生格式";
#[cfg(test)]
pub(crate) const ROBOT_DATASET_CARD: &str = "## 概述\n设备双手操作；info.json 声明4,928 episodes、5任务、30FPS。\n## 适用范围与本体 / 场景\nSome robot · indoor\n## 原生格式\nLeRobot v3 / Parquet + MP4\n## 样本组织\nepisode\n## 模态\n[\"RGB\",\"State\",\"Action\"]";
#[cfg(test)]
pub(crate) const TASK_DIRECTORY_DATASET_CARD: &str = "## 概述\n有 27 个任务目录；抽样视频，精确规模未知。\n## 原生格式\nMP4 + JSON\n## 样本组织\nepisode\n## 模态\n[\"RGB\",\"CameraCalibration\",\"TaskMetadata\"]\n## 历史数据说明\n```json\n{\"action\":\"robot commands\",\"depth\":true,\"episodeCount\":100}\n```\n## 读取方法\n有深度设备但没有枚举到深度文件；未来进行手部位姿估计。";
#[cfg(test)]
pub(crate) const APPROXIMATE_EPISODE_COUNT: &str = "约 100 episodes";
#[cfg(test)]
pub(crate) const MINIMUM_EPISODE_COUNT: &str = "至少 5 episodes";
#[cfg(test)]
pub(crate) const UNCERTAIN_MODALITIES_CARD: &str = "## 模态\n可能有 RGB 和 depth";
#[cfg(test)]
pub(crate) const CATALOG_COMPLETION_REQUEST: &str =
    "## 概述\n100 episodes\n## 原生格式\nParquet\n## 模态\n[\"RGB\"]";
#[cfg(test)]
pub(crate) const VIDEO_DATASET_CARD: &str = "## 原生格式\nMP4 + JSON\n## 模态\n[\"RGB\"]";
#[cfg(test)]
pub(crate) const CATALOG_COMPLETION_WITHOUT_EXECUTION: &str =
    "补充 catalog，未知不猜测，不执行数据处理或 Pipeline";
pub(crate) const HAND_POSE: &str = "手部位姿";
pub(crate) const HAND_POSTURE: &str = "手部姿态";
pub(crate) const HAND_POSITION: &str = "手部姿势";
pub(crate) const MODEL_INFERENCE: &str = "模型推理";
pub(crate) const POSE_ESTIMATION: &str = "姿态估计";
pub(crate) const VISION_MODEL: &str = "视觉模型";
pub(crate) const QUALITY: &str = "质量";
pub(crate) const ANOMALY: &str = "异常";
pub(crate) const DEDUPLICATE: &str = "去重";
pub(crate) const SYNC: &str = "同步";
pub(crate) const MANIPULATION: &str = "操作";

pub(crate) const MODALITIES: &str = "模态";
pub(crate) const EMBODIMENT: &str = "本体";
pub(crate) const TASK_TYPE: &str = "任务类型";
pub(crate) const SCENE_TYPE: &str = "场景类型";
pub(crate) const NODE: &str = "节点";
pub(crate) const CLUSTER: &str = "集群";
pub(crate) const ESTIMATE: &str = "估计";
pub(crate) const POSE: &str = "位姿";
pub(crate) const EXTRACT_FEATURES: &str = "抽取";
