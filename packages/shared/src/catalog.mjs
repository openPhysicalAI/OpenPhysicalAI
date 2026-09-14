export const centers = [
  {
    id: "data",
    name: "Data Center",
    shortName: "Data",
    icon: "DB",
    color: "#2563eb",
    description: "Manage object storage, real and synthetic datasets, episodes, quality and processing lineage",
    objectType: "DatasetVersion",
    actionLabel: "New dataset",
    assistantName: "Data Assistant",
    assistantIntro: "Inspect data, check quality, identify embodiments and scenes, and document findings."
  },
  {
    id: "asset",
    name: "Asset Center",
    shortName: "Assets",
    icon: "3D",
    color: "#7c3aed",
    description: "Manage robots, sensors, scenes, objects and assets in USD, URDF, 3DGS and other formats",
    objectType: "AssetVersion",
    actionLabel: "Register asset",
    assistantName: "Asset Assistant",
    assistantIntro: "Inspect asset structure, dependencies and physics properties, and advise on simulator compatibility."
  },
  {
    id: "scenario",
    name: "Scene Center",
    shortName: "Scene",
    icon: "SC",
    color: "#059669",
    description: "Assemble assets into scenes and tasks for simulation, training and evaluation",
    objectType: "ScenarioVersion",
    actionLabel: "Create scene",
    assistantName: "Scene Assistant",
    assistantIntro: "Assemble assets, routes and task rules; check collisions, reachability, rewards and termination conditions."
  },
  {
    id: "simulation",
    name: "Simulation Center",
    shortName: "Simulation",
    icon: "SIM",
    color: "#ea580c",
    description: "Run digital twins, batch simulations and synthetic data generation",
    objectType: "SimulationDefinition",
    actionLabel: "New simulation",
    assistantName: "Simulation Assistant",
    assistantIntro: "Configure simulators, parallelism and outputs; diagnose execution and real-to-sim issues."
  },
  {
    id: "training",
    name: "Training Center",
    shortName: "Training",
    icon: "RL",
    color: "#0f766e",
    description: "Manage RL, IL, offline RL and VLA definitions, experiments and policy versions",
    objectType: "TrainingDefinition",
    actionLabel: "New training definition",
    assistantName: "Training Assistant",
    assistantIntro: "Plan experiments and resources, monitor metrics, and compare checkpoints and candidate policies."
  },
  {
    id: "evaluation",
    name: "Evaluation Center",
    shortName: "Evaluation",
    icon: "EV",
    color: "#e11d48",
    description: "Evaluate benchmarks, robustness and regressions, and manage policy acceptance",
    objectType: "EvaluationDefinition",
    actionLabel: "New evaluation protocol",
    assistantName: "Evaluation Assistant",
    assistantIntro: "Design evaluation coverage, group failure cases, and propose data or scene improvements."
  },
  {
    id: "resource",
    name: "Resource Center",
    shortName: "Resources",
    icon: "GPU",
    color: "#d97706",
    description: "Manage SSH machines, Kubernetes clusters, capacity, quotas, reservations and costs",
    objectType: "ResourcePool",
    actionLabel: "Add resource",
    assistantName: "Resource Assistant",
    assistantIntro: "Check resource connectivity, match task requirements, and analyze capacity, failures and costs."
  }
];

export const centerMap = new Map(centers.map((center) => [center.id, center]));

export const pipeline = [
  { id: "asset", label: "Asset versions" },
  { id: "scenario", label: "Scene versions" },
  { id: "simulation", label: "Simulation runs" },
  { id: "data", label: "Dataset versions" },
  { id: "training", label: "Training experiments" },
  { id: "evaluation", label: "Policy evaluations" }
];

export function getCenter(id) {
  return centerMap.get(id);
}
