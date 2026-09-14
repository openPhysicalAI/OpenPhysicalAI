# Asset and scene library

Register a robot, environment, or prop in the Asset Center. Provide its native format, source URI, storage binding, coordinate system, and units. For assets with relative dependencies, register a package root that the backend can read. Open the asset preview to check its binding and file layout.

Create a scene from an empty scene or a template in the Scene Center. Select fixed versions of the environment and props, adjust position, rotation, and scale, and save. Opening the scene again loads the saved instance and its asset references. To use a different version of an asset, replace the reference in the scene.

- `GET /api/library` lists the library. `POST /api/library` creates an entry.
- `GET /api/library/{id}` retrieves an entry. `PATCH /api/library/{id}` updates it.
- `POST /api/library/{id}/instantiate` creates a scene instance from a template.
- `GET /api/assets/{id}/preview` and `GET /api/scenes/{id}/preview` return preview manifests. Source files are read through the bound backend and asset path.

Assets and scenes use `asset_versions` for version identity. Transforms, format parameters, and manifests are specific to each type. Rendering depends on browser capabilities, file format, and dependencies. If an asset fails to load, check the preview diagnostic, object permissions, and URI.
