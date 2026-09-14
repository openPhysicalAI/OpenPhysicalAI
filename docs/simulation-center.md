# Simulation Center

The Simulation Center registers engine compatibility, runtime environments, and task definitions. Isaac Sim, MuJoCo, and Genesis support a bounded physics check on a resource with the matching engine. Built-in capture recipes cover MuJoCo indoor driving and Isaac Sim H1 humanoid motion. General scene rollout, dataset replay, and policy training are outside the current executor contract.

## Register and verify a runtime

1. Register a reachable SSH or Kubernetes resource in the Resource Center.
2. Open **Simulation → Configure runtime**. Supply the precise engine version, backend, resource, absolute Python path, and resource requests. Kubernetes requires a digest-pinned image.
3. Create a physics check and review its queued run. Confirm submission, then inspect the evidence and logs.

The runtime catalog is stored as versioned module JSON. Editing a runtime or definition changes future runs. Historical runs retain their frozen settings and resource snapshots. A successful physics check applies to the recorded configuration, engine, and worker digest.

| Method | Path | Use |
| --- | --- | --- |
| GET | `/api/simulation-runtimes` | List engines, runtimes, and matching check evidence |
| POST | `/api/simulation-runtimes` | Register an environment |
| PATCH | `/api/simulation-runtimes/{id}` | Save an updated configuration |
| DELETE | `/api/simulation-runtimes/{id}` | Remove an unused runtime |
| POST | `/api/simulation-runtimes/{id}/checks` | Create a queued physics check |

The check uses a fixed plane and falling cube for 120 physics steps and verifies finite values and landing height. It performs no rendering, policy, or dataset operation. Engines must match their configured versions and backends. Isaac Sim requires a GPU to launch the application even when its physics backend is CPU. Genesis CUDA uses the configured GPU backend.

## MuJoCo indoor driving

Register a compatible MuJoCo runtime with its exact engine version, imageio, imageio-ffmpeg, and an offscreen rendering backend. Choose a writable output backend. Use **Indoor driving capture** to select the runtime, duration between 5 and 30 seconds, and speed between 0.2 and 0.8 m/s. Review the frozen plan and explicitly submit it.

The fixed differential-drive controller follows waypoints inside the built-in scene. The worker records RGB, depth, position, and wheel commands, then validates the resulting objects. The RGB video is 480 × 320 at 15 FPS.

## Isaac Sim H1 humanoid capture

Use Isaac Sim 5.1.0, a compatible RT Core GPU, the CPU physics backend, and a trusted immutable image. The operator must explicitly accept the Isaac Sim license. The runtime uses `/isaac-sim/python.sh`. SSH Docker can use a local image ID. Kubernetes needs a pullable digest-pinned image.

Use **Humanoid capture** to select a runtime and duration of 5 to 10 seconds. The built-in H1 flat-terrain policy drives joint targets. Output includes a fixed-camera 640 × 480, 25 FPS H.264 video, depth, and state for 19 joints. The scene USDA file refers to upstream USD dependencies, so the associated assets must remain reachable.

## Preview and publish

The six capture objects are `rgb.mp4`, `depth.npz`, `telemetry.jsonl`, the scene file (`scene.xml` or `scene.usda`), `config.json`, and `manifest.json`. Depth is stored as unsigned 16-bit millimeters. Telemetry records frame timing and transforms. The manifest records the frozen recipe and output digests.

Use the capture's preview after verification. Explicit publication reads the objects back, verifies their sizes and digests, and registers the output dataset. Repeat publication returns the same version. Generated data is linked to the producing run. External lineage requires a [configured service](dataset-lineage.md).

- Create with `POST /api/simulation/indoor-captures` or `POST /api/simulation/humanoid-captures`.
- Submit, synchronize, or cancel through `POST /api/runs/{id}/actions/{action}`.
- Use `GET /api/simulation/{capture-type}/{id}/preview` and `POST /api/simulation/{capture-type}/{id}/publish` to inspect or publish a verified capture.

The worker receives short-lived access scoped to its output objects. Engine and runtime checks use trusted built-in code and pinned inputs. See [remote execution](remote-execution.md) for resource setup. Run `npm run test:simulation` for worker, container, and UI regression tests. Actual rendering requires the corresponding engine and available resources.
