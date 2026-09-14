"""Platform-owned bounded differential-drive capture. No user code or external asset loading."""
import hashlib
import json
import math
import os
import platform
import tempfile
import urllib.request
from pathlib import Path

FILES = ("rgb.mp4", "depth.npz", "telemetry.jsonl", "scene.xml", "config.json", "manifest.json")
CONTENT_TYPES = {"rgb.mp4":"video/mp4", "depth.npz":"application/octet-stream", "telemetry.jsonl":"application/x-ndjson", "scene.xml":"application/xml", "config.json":"application/json", "manifest.json":"application/json"}


def scene_xml(scene):
    # Geometry comes from the versioned platform template, not arbitrary MJCF/asset URLs.
    shelves = "".join(f'<geom name="shelf{i}" type="box" pos="{x} {y} {z}" size=".65 .55 .7" rgba=".18 .3 .48 1"/>' for i, (x, y, z) in enumerate(scene["shelves"]))
    x, y, z = scene["start"]
    return f'''<mujoco model="indoor-driving-v1"><compiler angle="radian"/>
      <option timestep="0.004166666666666667" gravity="0 0 -9.81" integrator="implicitfast"/>
      <visual><global offwidth="480" offheight="320"/><map znear=".01" zfar="30"/><headlight ambient=".4 .4 .4" diffuse=".7 .7 .7" specular=".1 .1 .1"/></visual>
      <asset><texture name="floor" type="2d" builtin="checker" rgb1=".64 .66 .69" rgb2=".78 .79 .8" width="128" height="128"/><material name="floor" texture="floor" texrepeat="12 8" reflectance=".05"/></asset>
      <default><geom friction="1 .005 .0001" condim="3"/></default>
      <worldbody><light pos="-3 -2 4" dir="0 0 -1" diffuse=".7 .7 .7"/><light pos="3 2 4" dir="0 0 -1" diffuse=".7 .7 .7"/>
        <geom name="floor" type="plane" size="6 4 .1" material="floor"/>
        <geom name="wall_n" type="box" pos="0 4 1.3" size="6 .1 1.3" rgba=".8 .83 .87 1"/>
        <geom name="wall_s" type="box" pos="0 -4 1.3" size="6 .1 1.3" rgba=".8 .83 .87 1"/>
        <geom name="wall_e" type="box" pos="6 0 1.3" size=".1 4 1.3" rgba=".7 .75 .82 1"/>
        <geom name="wall_w" type="box" pos="-6 0 1.3" size=".1 4 1.3" rgba=".7 .75 .82 1"/>{shelves}
        <body name="base" pos="{x} {y} {z}"><freejoint name="root"/>
          <geom name="chassis" type="box" size=".30 .18 .08" mass="4" rgba=".12 .48 .75 1"/>
          <camera name="front" pos=".29 0 .38" xyaxes="0 -1 0 0 0 1" fovy="65"/>
          <geom type="box" pos="0 0 .16" size=".12 .12 .1" mass=".2" rgba=".2 .25 .3 1"/>
          <geom name="caster_f" type="sphere" pos=".24 0 -.15" size=".07" mass=".05" priority="1" friction=".001 .00001 .00001"/>
          <geom name="caster_r" type="sphere" pos="-.24 0 -.15" size=".07" mass=".05" priority="1" friction=".001 .00001 .00001"/>
          <body name="left" pos="0 .24 -.1"><joint name="left" axis="0 1 0" damping=".05" armature=".01"/><geom name="wheel_l" type="cylinder" size=".12 .035" quat=".70710678 .70710678 0 0" mass=".4" rgba=".12 .12 .14 1"/></body>
          <body name="right" pos="0 -.24 -.1"><joint name="right" axis="0 1 0" damping=".05" armature=".01"/><geom name="wheel_r" type="cylinder" size=".12 .035" quat=".70710678 .70710678 0 0" mass=".4" rgba=".12 .12 .14 1"/></body>
        </body></worldbody>
      <actuator><velocity name="left" joint="left" kv="5" ctrllimited="true" ctrlrange="-12 12" forcelimited="true" forcerange="-8 8"/><velocity name="right" joint="right" kv="5" ctrllimited="true" ctrlrange="-12 12" forcelimited="true" forcerange="-8 8"/></actuator>
    </mujoco>'''


def capture(spec, root):
    # CPU offscreen renderer on Linux; no GPU or visible window required.
    os.environ.setdefault("MUJOCO_GL", "osmesa" if platform.system() == "Linux" else "glfw")
    import mujoco
    import numpy as np
    import imageio.v2 as imageio
    config = spec["capture"]
    if mujoco.__version__ != spec["simulationRuntime"]["engineVersion"]:
        raise ValueError("MuJoCo version does not match frozen runtime")
    duration, fps, speed = config["durationSeconds"], config["fps"], config["speedMps"]
    if not (type(duration) is int and 5 <= duration <= 30 and fps == 15 and .2 <= speed <= .8):
        raise ValueError("capture limits exceeded")
    scene = config["scene"]
    if scene["id"] != "indoor-driving-room" or scene["version"] != "1":
        raise ValueError("unsupported scene template")
    xml = scene_xml(scene)
    (root / "scene.xml").write_text(xml)
    (root / "config.json").write_text(json.dumps(config, ensure_ascii=False))
    model = mujoco.MjModel.from_xml_path(str(root / "scene.xml"))
    data = mujoco.MjData(model)
    print("OPA_PHASE=scene_loaded: indoor-driving-room@1", flush=True)
    # Let wheel contacts settle before the recorded episode, then keep the actual engine clock.
    for _ in range(120): mujoco.mj_step(model, data)
    renderer = mujoco.Renderer(model, height=320, width=480)
    first = data.qpos[:3].copy()
    origin = float(data.time)
    target = 0
    depths, records = [], []
    collisions = 0
    path_length = 0.0
    min_std = 255.0
    video = imageio.get_writer(root / "rgb.mp4", fps=fps, codec="libx264", pixelformat="yuv420p", macro_block_size=16, ffmpeg_log_level="error", output_params=["-movflags", "+faststart"])
    print("OPA_PHASE=controller_and_sensor_capture", flush=True)
    try:
        for frame in range(duration * fps):
            for _ in range(240 // fps):
                q = data.qpos
                yaw = math.atan2(2*(q[3]*q[6]+q[4]*q[5]), 1-2*(q[5]*q[5]+q[6]*q[6]))
                goal = scene["waypoints"][target]
                dx, dy = goal[0]-q[0], goal[1]-q[1]
                if math.hypot(dx, dy) < .4:
                    target = (target+1) % len(scene["waypoints"])
                err = math.atan2(math.sin(math.atan2(dy, dx)-yaw), math.cos(math.atan2(dy, dx)-yaw))
                v = speed * max(.1, math.cos(err))
                omega = max(-1.6, min(1.6, 2.5*err))
                data.ctrl[:] = [(v-omega*.24)/.12, (v+omega*.24)/.12]
                last_position = data.qpos[:2].copy()
                mujoco.mj_step(model, data)
                path_length += float(np.linalg.norm(data.qpos[:2] - last_position))
                if not np.isfinite(data.qpos).all() or not np.isfinite(data.qvel).all():
                    raise ValueError("non-finite physical state")
                for c in data.contact:
                    names = [mujoco.mj_id2name(model, mujoco.mjtObj.mjOBJ_GEOM, int(i)) or "" for i in (c.geom1, c.geom2)]
                    if any(n.startswith(("wall_", "shelf")) for n in names) and any(n in ("chassis", "wheel_l", "wheel_r", "caster_f", "caster_r") for n in names):
                        collisions += 1
            mujoco.mj_forward(model, data)
            renderer.update_scene(data, camera="front")
            rgb = renderer.render().copy()
            min_std = min(min_std, float(rgb.std()))
            video.append_data(rgb)
            renderer.enable_depth_rendering()
            depth = renderer.render().copy()
            renderer.disable_depth_rendering()
            if not np.isfinite(depth).all() or (depth < 0).any():
                raise ValueError("invalid depth frame")
            depths.append(np.clip(depth*1000, 0, 65535).astype(np.uint16))
            records.append({"frame":frame,"videoPtsSeconds":frame/fps,"timeSeconds":float(data.time)-origin,"engineTimeSeconds":float(data.time),"position":data.qpos[:3].tolist(),"quaternionWxyz":data.qpos[3:7].tolist(),"wheelVelocityTargets":data.ctrl.copy().tolist(),"cameraPosition":data.cam_xpos[0].copy().tolist(),"cameraRotationRowMajor":data.cam_xmat[0].copy().tolist(),"waypoint":target})
    finally:
        video.close()
        renderer.close()
    count = len(records)
    # Decode the encoded video, not merely the frames passed to the encoder.
    reader = imageio.get_reader(root / "rgb.mp4")
    try:
        decoded = sum(1 for _ in reader)
    finally:
        reader.close()
    distance = float(np.linalg.norm(data.qpos[:2]-first[:2]))
    if decoded != count or distance < .5 or collisions or min_std < 5:
        raise ValueError("video/physical quality gate failed")
    np.savez_compressed(root / "depth.npz", depth_mm=np.stack(depths), time_seconds=np.array([r["timeSeconds"] for r in records]))
    with np.load(root / "depth.npz", allow_pickle=False) as saved:
        if saved["depth_mm"].shape != (count, 320, 480) or saved["depth_mm"].dtype != np.uint16:
            raise ValueError("depth shape/type mismatch")
        if not np.allclose(saved["time_seconds"], np.arange(1,count+1)/fps, atol=1e-8):
            raise ValueError("sensor synchronization mismatch")
    print("OPA_PHASE=encoded_video_and_depth_verified", flush=True)
    (root / "telemetry.jsonl").write_text("".join(json.dumps(r)+"\n" for r in records))
    files = []
    for name in FILES[:-1]:
        content = (root / name).read_bytes()
        if len(content) > 64*1024*1024: raise ValueError("artifact exceeds bounded size")
        files.append({"path":name,"sizeBytes":len(content),"sha256":hashlib.sha256(content).hexdigest()})
    manifest = {"schema":"openphysicalai.indoor-capture/v1","runId":spec["runId"],"captureFingerprint":spec["captureFingerprint"],"bundleDigest":spec["bundleDigest"],"engineId":"mujoco","engineVersion":mujoco.__version__,"sceneId":scene["id"],"sceneVersion":scene["version"],"driver":"differential_drive_waypoint_controller","controllerVersion":"1","physicsHz":240,"fps":fps,"width":480,"height":320,"frameCount":count,"decodedFrameCount":decoded,"durationSeconds":duration,"distanceMeters":distance,"collisionCount":collisions,"minFrameStd":min_std,"depthUnit":"millimeter","timestampConvention":"sampled after each 16 physics steps; all modalities share frame index and simulation time","camera":scene["camera"],"files":files}
    manifest["distanceMeters"] = path_length
    manifest["displacementMeters"] = distance
    focal = 160 / math.tan(math.radians(scene["camera"]["verticalFovDegrees"])/2)
    manifest["cameraIntrinsics"] = {"fx":focal,"fy":focal,"cx":239.5,"cy":159.5,"pixelConvention":"integer pixel centers; OpenGL camera points along -Z, +Y up"}
    (root / "manifest.json").write_text(json.dumps(manifest, ensure_ascii=False))
    return manifest


def execute_capture(spec, capture_fn=capture, files=FILES, content_types=CONTENT_TYPES):
    grants = spec.get("captureGrants", {})
    if set(grants) != set(files): raise ValueError("missing output object grants")
    class NoRedirect(urllib.request.HTTPRedirectHandler):
        def redirect_request(self, *args, **kwargs): return None
    opener = urllib.request.build_opener(NoRedirect())
    with tempfile.TemporaryDirectory(prefix="opa-indoor-") as directory:
        root = Path(directory)
        manifest = capture_fn(spec, root)
        hashes = {}
        for name in files:
            print("OPA_PHASE=upload_and_readback: " + name, flush=True)
            payload = (root / name).read_bytes()
            if not 0 < len(payload) <= 64*1024*1024: raise ValueError("artifact exceeds bounded size")
            try:
                with opener.open(urllib.request.Request(grants[name]["putUrl"], data=payload, method="PUT", headers={"Content-Type":content_types[name]}), timeout=60) as response:
                    if response.status not in (200,201,204): raise ValueError("upload failed")
                with opener.open(grants[name]["getUrl"], timeout=60) as response:
                    returned = response.read(len(payload)+1)
                    if response.headers.get_content_type() != content_types[name]:
                        raise ValueError("object media type mismatch")
                if returned != payload: raise ValueError("object readback mismatch")
            except Exception:
                raise ValueError("artifact upload/readback failed: " + name) from None
            hashes[name] = {"sha256":hashlib.sha256(payload).hexdigest(),"sizeBytes":len(payload)}
        return {"passed":True,"manifest":manifest,"objects":hashes,"uploaded":True,"renderingVerified":True,"policyExecuted":manifest.get("policyExecuted",False),"datasetPublished":False}
