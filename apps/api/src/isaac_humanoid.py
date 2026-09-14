"""Bounded Isaac Sim H1 policy rollout; fixed official assets, no user scripts."""
HUMANOID_FILES = ("rgb.mp4", "depth.npz", "telemetry.jsonl", "scene.usda", "config.json", "manifest.json")
_ISAAC_CAPTURE_APP = None


def isaac_version():
    import importlib.metadata
    from pathlib import Path
    try:
        return importlib.metadata.version("isaacsim")
    except importlib.metadata.PackageNotFoundError:
        # NVIDIA's standalone container has VERSION, not a pip distribution.
        return Path("/isaac-sim/VERSION").read_text().strip().split("-")[0]


def humanoid_capture(spec, root):
    import hashlib
    import json
    import os
    import faulthandler
    import numpy as np
    import cv2
    import imageio.v2 as imageio
    config = spec["capture"]
    version = isaac_version()
    if version != "5.1.0" or version != spec["simulationRuntime"]["engineVersion"]:
        raise ValueError("H1 capture requires the exact Isaac Sim 5.1.0 adapter")
    if spec["simulationRuntime"].get("acceptIsaacLicense") is not True:
        raise ValueError("Isaac license confirmation required")
    duration, fps = config["durationSeconds"], 25
    if type(duration) is not int or not 5 <= duration <= 10 or config["fps"] != fps:
        raise ValueError("invalid bounded H1 capture recipe")
    from isaacsim import SimulationApp
    print("OPA_PHASE=Isaac_startup", flush=True)
    faulthandler.dump_traceback_later(90, repeat=True)
    global _ISAAC_CAPTURE_APP
    app = _ISAAC_CAPTURE_APP = SimulationApp({"headless": True, "width": 640, "height": 480,
                         "renderer": "RayTracedLighting", "sync_loads": True, "anti_aliasing": 2,
                         "enable_cameras": True})
    writer = None
    try:
        from isaacsim.core.api import World
        from isaacsim.core.api.objects import FixedCuboid, GroundPlane
        from isaacsim.robot.policy.examples.controllers import PolicyController
        from isaacsim.robot.policy.examples.robots import H1FlatTerrainPolicy
        from isaacsim.sensors.camera import Camera
        from isaacsim.storage.native import get_assets_root_path
        from pxr import Gf, UsdLux, UsdGeom
        import omni.client
        import omni.usd
        # Public S3 object URLs work without directory-listing permission. Validate
        # the fixed root here and let the real USD/policy reads prove availability.
        assets = get_assets_root_path(skip_check=True)
        if assets != "https://omniverse-content-production.s3-us-west-2.amazonaws.com/Assets/Isaac/5.1":
            raise ValueError("official NVIDIA asset root unavailable")
        evidence = []

        class RecordedPolicy(H1FlatTerrainPolicy):
            def __init__(self, prim_path, name, usd_path, position):
                # Version-pinned H1 initialization, preserving NVIDIA's original
                # observation, inference, action and articulation implementations.
                # The upstream constructor probes S3 pseudo-directories first.
                PolicyController.__init__(self, name, prim_path, None, usd_path, position, None)
                self.load_policy(assets+"/Isaac/Samples/Policies/H1_Policies/h1_policy.pt",
                                 assets+"/Isaac/Samples/Policies/H1_Policies/h1_env.yaml")
                self._action_scale = 0.5
                self._previous_action = np.zeros(19)
                self._policy_counter = 0

            def load_policy(self, policy_path, environment_path):
                local = []
                for url, name in [(policy_path, "h1_policy.pt"), (environment_path, "h1_env.yaml")]:
                    status, _, data = omni.client.read_file(url)
                    payload = bytes(memoryview(data))
                    if status != omni.client.Result.OK or not 0 < len(payload) <= 32*1024*1024:
                        raise ValueError("official policy asset download failed")
                    path = root / name
                    path.write_bytes(payload)
                    evidence.append({"uri": url, "sha256": hashlib.sha256(payload).hexdigest(), "sizeBytes":len(payload)})
                    local.append(str(path))
                # Execute exactly the bytes whose hashes were recorded, not a second download.
                super().load_policy(*local)

        world = World(stage_units_in_meters=1, physics_dt=1/200, rendering_dt=1/fps, device="cpu")
        print("OPA_PHASE=H1_local_scene", flush=True)
        world.scene.add(GroundPlane(prim_path="/World/Ground", size=20, color=np.array([.55,.57,.6])))
        for name, pos, scale in [("back_wall", [0,4,1.5],[12,.15,3]), ("end_wall",[6,0,1.5],[.15,8,3]), ("shelf",[3,2,.7],[1.4,.7,1.4])]:
            world.scene.add(FixedCuboid(prim_path="/World/"+name, name=name,
                position=np.array(pos), scale=np.array(scale), size=1, color=np.array([.35,.43,.55])))
        stage = omni.usd.get_context().get_stage()
        light = UsdLux.DomeLight.Define(stage, "/World/Light")
        light.CreateIntensityAttr(1500)
        usd = assets + "/Isaac/Robots/Unitree/H1/h1.usd"
        print("OPA_PHASE=H1_official_USD_and_policy", flush=True)
        robot = RecordedPolicy(prim_path="/World/H1", name="H1", usd_path=usd, position=np.array([0.,0.,1.05]))
        print("OPA_PHASE=H1_camera_initialization", flush=True)
        # No separate camera rate: sample every explicit world.render() below.
        # Camera frequency validation otherwise uses Kit's default 60 Hz clock.
        camera = Camera(prim_path="/World/Camera", name="capture_camera", resolution=(640,480))
        # Focal length and authored aperture share USD's optical unit scale;
        # their ratio widens the field of view to include the 5–10 s walk.
        UsdGeom.Camera.Get(stage, "/World/Camera").GetFocalLengthAttr().Set(18.0)
        eye = Gf.Vec3d(4,-5,2.7)
        pose = Gf.Matrix4d().SetLookAt(eye, Gf.Vec3d(1,0,1), Gf.Vec3d(0,0,1)).GetInverse()
        rotation = pose.ExtractRotationQuat()
        camera.set_world_pose(position=np.array(eye), orientation=np.array([rotation.GetReal(), *rotation.GetImaginary()]), camera_axes="usd")
        world.reset()
        print("OPA_PHASE=H1_articulation_initialization", flush=True)
        robot.initialize()
        camera.initialize()
        camera.add_distance_to_image_plane_to_frame()
        # Warm renderer while physics is paused; recorded state begins at engine time zero.
        for _ in range(20): world.render()
        stage.GetRootLayer().Export(str(root / "scene.usda"))
        (root / "config.json").write_text(json.dumps(config))
        print("OPA_PHASE=H1_scene_policy_and_camera_loaded", flush=True)
        writer = imageio.get_writer(root / "rgb.mp4", fps=fps, codec="libx264", pixelformat="yuv420p", output_params=["-movflags", "+faststart"])
        rows, depths, min_std, distance = [], [], 255., 0.
        previous = robot.robot.get_world_pose()[0].copy()
        origin = float(world.current_time)
        command = np.array([.4,0,0])
        for frame in range(duration*fps):
            for _ in range(8):
                robot.forward(1/200, command)
                world.step(render=False)
            world.render()
            rgba = camera.get_rgba()
            depth = camera.get_current_frame().get("distance_to_image_plane")
            if rgba.shape != (480,640,4) or depth is None or depth.shape != (480,640):
                raise ValueError("camera frame unavailable or wrong dimensions")
            rgb = np.asarray(rgba[:,:,:3],dtype=np.uint8)
            min_std = min(min_std, float(rgb.std()))
            writer.append_data(rgb)
            # Infinite rays are background, represented by depth 0 (invalid).
            valid = np.isfinite(depth) & (depth > 0)
            depth_mm = np.zeros((480,640),dtype=np.uint16)
            depth_mm[valid] = np.clip(depth[valid]*1000,1,65535).astype(np.uint16)
            depths.append(depth_mm)
            position, rotation = robot.robot.get_world_pose()
            joints = robot.robot.get_joint_positions()
            velocity = robot.robot.get_joint_velocities()
            action = robot.robot.get_applied_action().joint_positions
            values = np.concatenate([position,rotation,joints,velocity,action])
            if not np.isfinite(values).all() or not .65 < position[2] < 1.5:
                raise ValueError("H1 fell or produced invalid physical state")
            distance += float(np.linalg.norm(position[:2]-previous[:2])); previous=position.copy()
            rows.append({"frame":frame,"videoPtsSeconds":frame/fps,"timeSeconds":float(world.current_time)-origin,
                "engineTimeSeconds":float(world.current_time),"position":position.tolist(),"quaternionWxyz":rotation.tolist(),
                "jointPositions":joints.tolist(),"jointVelocities":velocity.tolist(),"jointTargets":action.tolist(),"velocityCommand":command.tolist()})
            if (frame+1) % fps == 0: print("OPA_PHASE=H1_frames_captured:"+str(frame+1), flush=True)
        writer.close(); writer=None
        video = cv2.VideoCapture(str(root / "rgb.mp4")); decoded=0
        while video.read()[0]: decoded+=1
        video.release()
        if decoded != len(rows) or distance < .5 or min_std < 5:
            raise ValueError("H1 capture video or motion quality gate failed")
        np.savez_compressed(root / "depth.npz", depth_mm=np.stack(depths), time_seconds=np.array([r["timeSeconds"] for r in rows]))
        (root / "telemetry.jsonl").write_text("".join(json.dumps(r)+"\n" for r in rows))
        files = []
        for name in HUMANOID_FILES[:-1]:
            content = (root/name).read_bytes()
            files.append({"path":name,"sizeBytes":len(content),"sha256":hashlib.sha256(content).hexdigest()})
        manifest={"schema":"openphysicalai.humanoid-capture/v1","runId":spec["runId"],"captureFingerprint":spec["captureFingerprint"],"bundleDigest":spec["bundleDigest"],
            "engineId":"isaac-sim","engineVersion":version,"sceneId":"h1-indoor-walk","sceneVersion":"1","robot":"Unitree H1",
            "robotAssetUri":usd,"policyAssets":evidence,"policyExecuted":True,"driver":"H1FlatTerrainPolicy","controllerVersion":"1",
            "physicsHz":200,"fps":fps,"width":640,"height":480,"frameCount":len(rows),"decodedFrameCount":decoded,"durationSeconds":duration,
            "distanceMeters":distance,"minFrameStd":min_std,"minimumBaseHeight":min(r["position"][2] for r in rows),"depthUnit":"millimeter","invalidDepth":0,
            "jointNames":robot.robot.dof_names,"cameraIntrinsics":camera.get_intrinsics_matrix().tolist(),"cameraPosition":list(eye),
            "cameraQuaternionWxyz":camera.get_world_pose(camera_axes="usd")[1].tolist(),
            "sceneDependenciesBundled":False,"timestampConvention":"state and RGB-D sampled after each 8 physics steps; fixed observer camera; joint angles in radians; quaternions wxyz","files":files}
        (root/"manifest.json").write_text(json.dumps(manifest))
        print("OPA_PHASE=H1_video_depth_and_state_verified", flush=True)
        return manifest
    finally:
        faulthandler.cancel_dump_traceback_later()
        if writer is not None: writer.close()
        # Kit fast shutdown terminates Python. Keep it alive through upload and
        # the OPA_RESULT write; the entry point closes it only after reporting.


def execute_humanoid(spec):
    types = {**CONTENT_TYPES, "scene.usda":"text/plain"}
    return execute_capture(spec, capture_fn=humanoid_capture, files=HUMANOID_FILES, content_types=types)
