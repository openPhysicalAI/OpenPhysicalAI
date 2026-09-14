-- PostgreSQL schema for OpenPhysicalAI.

CREATE TABLE activity_log (
    id text NOT NULL,
    domain text NOT NULL,
    title text NOT NULL,
    tone text NOT NULL,
    created_at text NOT NULL
);

CREATE TABLE asset_versions (
    id text NOT NULL,
    name text NOT NULL,
    version text NOT NULL,
    asset_type text NOT NULL,
    lifecycle text NOT NULL,
    native_format text,
    source_uri text,
    metadata_json text NOT NULL,
    external_key text,
    revision bigint DEFAULT 1 NOT NULL,
    created_at text NOT NULL,
    updated_at text NOT NULL,
    storage_backend_id text,
    CONSTRAINT asset_backend_single_authority CHECK ((((metadata_json)::jsonb #> '{source,storageBackendId}'::text[]) IS NULL)),
    CONSTRAINT asset_shape CHECK (((revision > 0) AND (asset_type = ANY (ARRAY['robot'::text, 'object'::text, 'sensor'::text, 'environment'::text, 'scene'::text, 'material'::text, 'other'::text])) AND (lifecycle = ANY (ARRAY['draft'::text, 'published'::text, 'archived'::text])) AND (jsonb_typeof((metadata_json)::jsonb) = 'object'::text)))
);

CREATE TABLE compute_resources (
    id text NOT NULL,
    kind text NOT NULL,
    center_id text NOT NULL,
    external_key text,
    created_at text NOT NULL,
    updated_at text NOT NULL,
    revision bigint NOT NULL,
    details_json text NOT NULL,
    name text,
    version text,
    status text,
    resource_type text,
    credential_ref text,
    checked_at text,
    CONSTRAINT compute_resources_check CHECK (((revision >= 0) AND ((revision >= 1) OR (kind = 'assistant_session'::text)))),
    CONSTRAINT compute_resources_check1 CHECK (((kind = 'item'::text) AND (center_id = 'resource'::text))),
    CONSTRAINT compute_resources_details_json_check CHECK ((jsonb_typeof((details_json)::jsonb) = 'object'::text)),
    CONSTRAINT compute_resources_details_json_check1 CHECK ((((details_json)::jsonb #> '{name}'::text[]) IS NULL)),
    CONSTRAINT compute_resources_details_json_check10 CHECK ((NOT ((details_json)::jsonb ? 'id'::text))),
    CONSTRAINT compute_resources_details_json_check2 CHECK ((((details_json)::jsonb #> '{version}'::text[]) IS NULL)),
    CONSTRAINT compute_resources_details_json_check3 CHECK ((((details_json)::jsonb #> '{status}'::text[]) IS NULL)),
    CONSTRAINT compute_resources_details_json_check4 CHECK ((((details_json)::jsonb #> '{resourceType}'::text[]) IS NULL)),
    CONSTRAINT compute_resources_details_json_check5 CHECK ((((details_json)::jsonb #> '{credentialRef}'::text[]) IS NULL)),
    CONSTRAINT compute_resources_details_json_check6 CHECK ((((details_json)::jsonb #> '{lastCheckedAt}'::text[]) IS NULL)),
    CONSTRAINT compute_resources_details_json_check7 CHECK ((NOT ((details_json)::jsonb ? 'createdAt'::text))),
    CONSTRAINT compute_resources_details_json_check8 CHECK ((NOT ((details_json)::jsonb ? 'updatedAt'::text))),
    CONSTRAINT compute_resources_details_json_check9 CHECK ((NOT ((details_json)::jsonb ? 'revision'::text)))
);

CREATE TABLE dataset_versions (
    id text NOT NULL,
    name text NOT NULL,
    version text NOT NULL,
    lifecycle text NOT NULL,
    external_key text,
    source_uri text,
    metadata_json jsonb NOT NULL,
    created_at text NOT NULL,
    updated_at text NOT NULL,
    storage_backend_id text,
    readme text DEFAULT ''::text NOT NULL,
    revision bigint DEFAULT 1 NOT NULL,
    tags_json jsonb DEFAULT '[]'::jsonb NOT NULL,
    deleted_at text,
    lineage_pending text,
    report_refs_json jsonb DEFAULT '{}'::jsonb NOT NULL,
    legacy_deleted_ref text,
    CONSTRAINT dataset_shape CHECK (((lifecycle = ANY (ARRAY['draft'::text, 'registered'::text, 'published'::text, 'archived'::text])) AND (jsonb_typeof(metadata_json) = 'object'::text) AND (jsonb_typeof(tags_json) = 'array'::text))),
    CONSTRAINT dataset_versions_check CHECK (((legacy_deleted_ref IS NULL) OR ((deleted_at IS NOT NULL) AND (legacy_deleted_ref <> id)))),
    CONSTRAINT dataset_versions_report_refs_json_check CHECK ((jsonb_typeof(report_refs_json) = 'object'::text)),
    CONSTRAINT dataset_versions_revision_check CHECK ((revision > 0))
);

CREATE TABLE policy_versions (
    id text NOT NULL,
    kind text NOT NULL,
    center_id text NOT NULL,
    external_key text,
    created_at text NOT NULL,
    updated_at text NOT NULL,
    revision bigint NOT NULL,
    details_json text NOT NULL,
    name text,
    version text,
    availability text,
    producer_run_id text,
    definition_id text,
    checkpoint_uri text,
    storage_backend_id text,
    dataset_id text,
    scene_id text,
    CONSTRAINT policy_versions_check1 CHECK (((revision >= 0) AND ((revision >= 1) OR (kind = 'assistant_session'::text)))),
    CONSTRAINT policy_versions_check2 CHECK (((kind = 'policy'::text) AND (center_id = 'training'::text))),
    CONSTRAINT policy_versions_details_json_check CHECK ((jsonb_typeof((details_json)::jsonb) = 'object'::text)),
    CONSTRAINT policy_versions_details_json_check1 CHECK ((((details_json)::jsonb #> '{name}'::text[]) IS NULL)),
    CONSTRAINT policy_versions_details_json_check10 CHECK ((NOT ((details_json)::jsonb ? 'createdAt'::text))),
    CONSTRAINT policy_versions_details_json_check11 CHECK ((NOT ((details_json)::jsonb ? 'updatedAt'::text))),
    CONSTRAINT policy_versions_details_json_check12 CHECK ((NOT ((details_json)::jsonb ? 'revision'::text))),
    CONSTRAINT policy_versions_details_json_check13 CHECK ((NOT ((details_json)::jsonb ? 'id'::text))),
    CONSTRAINT policy_versions_details_json_check14 CHECK ((NOT ((details_json)::jsonb ? 'status'::text))),
    CONSTRAINT policy_versions_details_json_check2 CHECK ((((details_json)::jsonb #> '{version}'::text[]) IS NULL)),
    CONSTRAINT policy_versions_details_json_check3 CHECK ((((details_json)::jsonb #> '{availability}'::text[]) IS NULL)),
    CONSTRAINT policy_versions_details_json_check4 CHECK ((((details_json)::jsonb #> '{trainingRunId}'::text[]) IS NULL)),
    CONSTRAINT policy_versions_details_json_check5 CHECK ((((details_json)::jsonb #> '{trainingDefinitionId}'::text[]) IS NULL)),
    CONSTRAINT policy_versions_details_json_check6 CHECK ((((details_json)::jsonb #> '{checkpointUri}'::text[]) IS NULL)),
    CONSTRAINT policy_versions_details_json_check7 CHECK ((((details_json)::jsonb #> '{storageBackendId}'::text[]) IS NULL)),
    CONSTRAINT policy_versions_details_json_check8 CHECK ((((details_json)::jsonb #> '{datasetId}'::text[]) IS NULL)),
    CONSTRAINT policy_versions_details_json_check9 CHECK ((((details_json)::jsonb #> '{scenarioId}'::text[]) IS NULL))
);

CREATE TABLE storage_backends (
    id text NOT NULL,
    kind text NOT NULL,
    center_id text NOT NULL,
    external_key text,
    created_at text NOT NULL,
    updated_at text NOT NULL,
    revision bigint NOT NULL,
    details_json text NOT NULL,
    name text,
    status text,
    is_default bigint,
    provider text,
    endpoint text,
    bucket text,
    region text,
    credential_ref text,
    prefix text,
    checked_at text,
    CONSTRAINT storage_backends_check CHECK (((revision >= 0) AND ((revision >= 1) OR (kind = 'assistant_session'::text)))),
    CONSTRAINT storage_backends_check1 CHECK (((kind = 'storage_backend'::text) AND (center_id = 'settings'::text))),
    CONSTRAINT storage_backends_details_json_check CHECK ((jsonb_typeof((details_json)::jsonb) = 'object'::text)),
    CONSTRAINT storage_backends_details_json_check1 CHECK ((((details_json)::jsonb #> '{name}'::text[]) IS NULL)),
    CONSTRAINT storage_backends_details_json_check10 CHECK ((((details_json)::jsonb #> '{lastCheckedAt}'::text[]) IS NULL)),
    CONSTRAINT storage_backends_details_json_check11 CHECK ((NOT ((details_json)::jsonb ? 'createdAt'::text))),
    CONSTRAINT storage_backends_details_json_check12 CHECK ((NOT ((details_json)::jsonb ? 'updatedAt'::text))),
    CONSTRAINT storage_backends_details_json_check13 CHECK ((NOT ((details_json)::jsonb ? 'revision'::text))),
    CONSTRAINT storage_backends_details_json_check14 CHECK ((NOT ((details_json)::jsonb ? 'id'::text))),
    CONSTRAINT storage_backends_details_json_check2 CHECK ((((details_json)::jsonb #> '{status}'::text[]) IS NULL)),
    CONSTRAINT storage_backends_details_json_check3 CHECK ((((details_json)::jsonb #> '{isDefault}'::text[]) IS NULL)),
    CONSTRAINT storage_backends_details_json_check4 CHECK ((((details_json)::jsonb #> '{provider}'::text[]) IS NULL)),
    CONSTRAINT storage_backends_details_json_check5 CHECK ((((details_json)::jsonb #> '{endpoint}'::text[]) IS NULL)),
    CONSTRAINT storage_backends_details_json_check6 CHECK ((((details_json)::jsonb #> '{bucket}'::text[]) IS NULL)),
    CONSTRAINT storage_backends_details_json_check7 CHECK ((((details_json)::jsonb #> '{region}'::text[]) IS NULL)),
    CONSTRAINT storage_backends_details_json_check8 CHECK ((((details_json)::jsonb #> '{credentialRef}'::text[]) IS NULL)),
    CONSTRAINT storage_backends_details_json_check9 CHECK ((((details_json)::jsonb #> '{prefix}'::text[]) IS NULL)),
    CONSTRAINT storage_backends_is_default_check CHECK (((is_default IS NULL) OR (is_default = ANY (ARRAY[(0)::bigint, (1)::bigint]))))
);

CREATE TABLE task_runs (
    id text NOT NULL,
    kind text NOT NULL,
    center_id text NOT NULL,
    external_key text,
    created_at text NOT NULL,
    updated_at text NOT NULL,
    revision bigint NOT NULL,
    details_json text NOT NULL,
    name text,
    status text,
    progress bigint,
    status_message text,
    run_type text,
    resource_id text,
    storage_backend_id text,
    output_uri text,
    definition_id text,
    workflow_definition_id text,
    parent_run_id text,
    node_key text,
    dataset_id text,
    source_dataset_id text,
    output_dataset_id text,
    workflow_source_id text,
    workflow_resource_id text,
    retry_of text,
    attempt bigint,
    next_poll_at bigint,
    started_at text,
    finished_at text,
    request_sha256 text,
    CONSTRAINT task_runs_attempt_check CHECK (((attempt IS NULL) OR (attempt >= 0))),
    CONSTRAINT task_runs_check1 CHECK (((revision >= 0) AND ((revision >= 1) OR (kind = 'assistant_session'::text)))),
    CONSTRAINT task_runs_check2 CHECK ((((kind = 'run'::text) AND (center_id = ANY (ARRAY['data'::text, 'simulation'::text, 'training'::text, 'evaluation'::text]))) OR ((kind = 'workflow_run'::text) AND (center_id = 'workflows'::text)))),
    CONSTRAINT task_runs_details_json_check CHECK ((jsonb_typeof((details_json)::jsonb) = 'object'::text)),
    CONSTRAINT task_runs_details_json_check1 CHECK ((((details_json)::jsonb #> '{name}'::text[]) IS NULL)),
    CONSTRAINT task_runs_details_json_check10 CHECK ((((details_json)::jsonb #> '{definitionId}'::text[]) IS NULL)),
    CONSTRAINT task_runs_details_json_check11 CHECK ((((details_json)::jsonb #> '{config,workflowRunId}'::text[]) IS NULL)),
    CONSTRAINT task_runs_details_json_check12 CHECK ((((details_json)::jsonb #> '{config,workflowNodeId}'::text[]) IS NULL)),
    CONSTRAINT task_runs_details_json_check13 CHECK ((((details_json)::jsonb #> '{config,datasetId}'::text[]) IS NULL)),
    CONSTRAINT task_runs_details_json_check14 CHECK ((((details_json)::jsonb #> '{config,sourceDatasetId}'::text[]) IS NULL)),
    CONSTRAINT task_runs_details_json_check15 CHECK ((((details_json)::jsonb #> '{config,outputDatasetId}'::text[]) IS NULL)),
    CONSTRAINT task_runs_details_json_check16 CHECK ((((details_json)::jsonb #> '{binding,sourceDatasetId}'::text[]) IS NULL)),
    CONSTRAINT task_runs_details_json_check17 CHECK ((((details_json)::jsonb #> '{binding,resourceId}'::text[]) IS NULL)),
    CONSTRAINT task_runs_details_json_check18 CHECK ((((details_json)::jsonb #> '{retryOf}'::text[]) IS NULL)),
    CONSTRAINT task_runs_details_json_check19 CHECK ((((details_json)::jsonb #> '{attempt}'::text[]) IS NULL)),
    CONSTRAINT task_runs_details_json_check2 CHECK ((((details_json)::jsonb #> '{status}'::text[]) IS NULL)),
    CONSTRAINT task_runs_details_json_check20 CHECK ((((details_json)::jsonb #> '{execution,nextPollAt}'::text[]) IS NULL)),
    CONSTRAINT task_runs_details_json_check21 CHECK ((((details_json)::jsonb #> '{startedAt}'::text[]) IS NULL)),
    CONSTRAINT task_runs_details_json_check22 CHECK ((((details_json)::jsonb #> '{finishedAt}'::text[]) IS NULL)),
    CONSTRAINT task_runs_details_json_check23 CHECK ((((details_json)::jsonb #> '{requestSha256}'::text[]) IS NULL)),
    CONSTRAINT task_runs_details_json_check24 CHECK ((NOT ((details_json)::jsonb ? 'createdAt'::text))),
    CONSTRAINT task_runs_details_json_check25 CHECK ((NOT ((details_json)::jsonb ? 'updatedAt'::text))),
    CONSTRAINT task_runs_details_json_check26 CHECK ((NOT ((details_json)::jsonb ? 'revision'::text))),
    CONSTRAINT task_runs_details_json_check27 CHECK ((NOT ((details_json)::jsonb ? 'id'::text))),
    CONSTRAINT task_runs_details_json_check3 CHECK ((((details_json)::jsonb #> '{progress}'::text[]) IS NULL)),
    CONSTRAINT task_runs_details_json_check4 CHECK ((((details_json)::jsonb #> '{statusMessage}'::text[]) IS NULL)),
    CONSTRAINT task_runs_details_json_check5 CHECK ((((details_json)::jsonb #> '{type}'::text[]) IS NULL)),
    CONSTRAINT task_runs_details_json_check6 CHECK ((((details_json)::jsonb #> '{resourceId}'::text[]) IS NULL)),
    CONSTRAINT task_runs_details_json_check7 CHECK ((((details_json)::jsonb #> '{storageBackendId}'::text[]) IS NULL)),
    CONSTRAINT task_runs_details_json_check8 CHECK ((((details_json)::jsonb #> '{outputUri}'::text[]) IS NULL)),
    CONSTRAINT task_runs_details_json_check9 CHECK ((((details_json)::jsonb #> '{config,definitionId}'::text[]) IS NULL)),
    CONSTRAINT task_runs_progress_check CHECK (((progress IS NULL) OR ((progress >= 0) AND (progress <= 100)))),
    CONSTRAINT task_runs_status_check CHECK (((status IS NULL) OR (status = ANY (ARRAY['queued'::text, 'created'::text, 'blocked'::text, 'submitting'::text, 'submitted'::text, 'running'::text, 'cancelling'::text, 'unknown'::text, 'completed'::text, 'succeeded'::text, 'failed'::text, 'cancelled'::text, 'not_submitted'::text]))))
);

CREATE VIEW v2_activity_log_records AS
 SELECT activity_log.id,
    'activity'::text AS kind,
    activity_log.domain AS center_id,
    NULL::text AS external_key,
    (jsonb_build_object('id', activity_log.id, 'centerId', activity_log.domain, 'title', activity_log.title, 'tone', activity_log.tone, 'createdAt', activity_log.created_at))::text AS payload_json,
    activity_log.created_at,
    activity_log.created_at AS updated_at
   FROM activity_log;

CREATE VIEW v2_compute_resources_records AS
 SELECT compute_resources.id,
    compute_resources.kind,
    compute_resources.center_id,
    compute_resources.external_key,
    (((compute_resources.details_json)::jsonb || jsonb_strip_nulls(jsonb_build_object('createdAt', compute_resources.created_at, 'credentialRef', compute_resources.credential_ref, 'id', compute_resources.id, 'lastCheckedAt', compute_resources.checked_at, 'name', compute_resources.name, 'resourceType', compute_resources.resource_type, 'revision', compute_resources.revision, 'status', compute_resources.status, 'updatedAt', compute_resources.updated_at, 'version', compute_resources.version))))::text AS payload_json,
    compute_resources.created_at,
    compute_resources.updated_at
   FROM compute_resources;

CREATE VIEW v2_policy_versions_records AS
 SELECT policy_versions.id,
    policy_versions.kind,
    policy_versions.center_id,
    policy_versions.external_key,
    (((policy_versions.details_json)::jsonb || jsonb_strip_nulls(jsonb_build_object('availability', policy_versions.availability, 'checkpointUri', policy_versions.checkpoint_uri, 'createdAt', policy_versions.created_at, 'datasetId', policy_versions.dataset_id, 'id', policy_versions.id, 'name', policy_versions.name, 'revision', policy_versions.revision, 'scenarioId', policy_versions.scene_id, 'storageBackendId', policy_versions.storage_backend_id, 'trainingDefinitionId', policy_versions.definition_id, 'trainingRunId', policy_versions.producer_run_id, 'updatedAt', policy_versions.updated_at, 'version', policy_versions.version))))::text AS payload_json,
    policy_versions.created_at,
    policy_versions.updated_at
   FROM policy_versions;

CREATE VIEW v2_storage_backends_records AS
 SELECT storage_backends.id,
    storage_backends.kind,
    storage_backends.center_id,
    storage_backends.external_key,
    (((storage_backends.details_json)::jsonb || jsonb_strip_nulls(jsonb_build_object('bucket', storage_backends.bucket, 'createdAt', storage_backends.created_at, 'credentialRef', storage_backends.credential_ref, 'endpoint', storage_backends.endpoint, 'id', storage_backends.id, 'isDefault', (storage_backends.is_default = 1), 'lastCheckedAt', storage_backends.checked_at, 'name', storage_backends.name, 'prefix', storage_backends.prefix, 'provider', storage_backends.provider, 'region', storage_backends.region, 'revision', storage_backends.revision, 'status', storage_backends.status, 'updatedAt', storage_backends.updated_at))))::text AS payload_json,
    storage_backends.created_at,
    storage_backends.updated_at
   FROM storage_backends;

CREATE VIEW v2_task_runs_records AS
 SELECT task_runs.id,
    task_runs.kind,
    task_runs.center_id,
    task_runs.external_key,
    (
        CASE
            WHEN ((jsonb_typeof(((task_runs.details_json)::jsonb -> 'execution'::text)) = 'object'::text) OR (task_runs.next_poll_at IS NOT NULL)) THEN (
            CASE
                WHEN ((jsonb_typeof(((task_runs.details_json)::jsonb -> 'config'::text)) = 'object'::text) OR (task_runs.dataset_id IS NOT NULL) OR (task_runs.definition_id IS NOT NULL) OR (task_runs.output_dataset_id IS NOT NULL) OR (task_runs.source_dataset_id IS NOT NULL) OR (task_runs.node_key IS NOT NULL) OR (task_runs.parent_run_id IS NOT NULL)) THEN (
                CASE
                    WHEN ((jsonb_typeof(((task_runs.details_json)::jsonb -> 'binding'::text)) = 'object'::text) OR (task_runs.workflow_resource_id IS NOT NULL) OR (task_runs.workflow_source_id IS NOT NULL)) THEN (((task_runs.details_json)::jsonb || jsonb_strip_nulls(jsonb_build_object('attempt', task_runs.attempt, 'createdAt', task_runs.created_at, 'definitionId', task_runs.workflow_definition_id, 'finishedAt', task_runs.finished_at, 'id', task_runs.id, 'name', task_runs.name, 'outputUri', task_runs.output_uri, 'progress', task_runs.progress, 'requestSha256', task_runs.request_sha256, 'resourceId', task_runs.resource_id, 'retryOf', task_runs.retry_of, 'revision', task_runs.revision, 'startedAt', task_runs.started_at, 'status', task_runs.status, 'statusMessage', task_runs.status_message, 'storageBackendId', task_runs.storage_backend_id, 'type', task_runs.run_type, 'updatedAt', task_runs.updated_at))) || jsonb_build_object('binding', (COALESCE(((task_runs.details_json)::jsonb -> 'binding'::text), '{}'::jsonb) || jsonb_strip_nulls(jsonb_build_object('resourceId', task_runs.workflow_resource_id, 'sourceDatasetId', task_runs.workflow_source_id)))))
                    ELSE ((task_runs.details_json)::jsonb || jsonb_strip_nulls(jsonb_build_object('attempt', task_runs.attempt, 'createdAt', task_runs.created_at, 'definitionId', task_runs.workflow_definition_id, 'finishedAt', task_runs.finished_at, 'id', task_runs.id, 'name', task_runs.name, 'outputUri', task_runs.output_uri, 'progress', task_runs.progress, 'requestSha256', task_runs.request_sha256, 'resourceId', task_runs.resource_id, 'retryOf', task_runs.retry_of, 'revision', task_runs.revision, 'startedAt', task_runs.started_at, 'status', task_runs.status, 'statusMessage', task_runs.status_message, 'storageBackendId', task_runs.storage_backend_id, 'type', task_runs.run_type, 'updatedAt', task_runs.updated_at)))
                END || jsonb_build_object('config', (COALESCE(((task_runs.details_json)::jsonb -> 'config'::text), '{}'::jsonb) || jsonb_strip_nulls(jsonb_build_object('datasetId', task_runs.dataset_id, 'definitionId', task_runs.definition_id, 'outputDatasetId', task_runs.output_dataset_id, 'sourceDatasetId', task_runs.source_dataset_id, 'workflowNodeId', task_runs.node_key, 'workflowRunId', task_runs.parent_run_id)))))
                ELSE
                CASE
                    WHEN ((jsonb_typeof(((task_runs.details_json)::jsonb -> 'binding'::text)) = 'object'::text) OR (task_runs.workflow_resource_id IS NOT NULL) OR (task_runs.workflow_source_id IS NOT NULL)) THEN (((task_runs.details_json)::jsonb || jsonb_strip_nulls(jsonb_build_object('attempt', task_runs.attempt, 'createdAt', task_runs.created_at, 'definitionId', task_runs.workflow_definition_id, 'finishedAt', task_runs.finished_at, 'id', task_runs.id, 'name', task_runs.name, 'outputUri', task_runs.output_uri, 'progress', task_runs.progress, 'requestSha256', task_runs.request_sha256, 'resourceId', task_runs.resource_id, 'retryOf', task_runs.retry_of, 'revision', task_runs.revision, 'startedAt', task_runs.started_at, 'status', task_runs.status, 'statusMessage', task_runs.status_message, 'storageBackendId', task_runs.storage_backend_id, 'type', task_runs.run_type, 'updatedAt', task_runs.updated_at))) || jsonb_build_object('binding', (COALESCE(((task_runs.details_json)::jsonb -> 'binding'::text), '{}'::jsonb) || jsonb_strip_nulls(jsonb_build_object('resourceId', task_runs.workflow_resource_id, 'sourceDatasetId', task_runs.workflow_source_id)))))
                    ELSE ((task_runs.details_json)::jsonb || jsonb_strip_nulls(jsonb_build_object('attempt', task_runs.attempt, 'createdAt', task_runs.created_at, 'definitionId', task_runs.workflow_definition_id, 'finishedAt', task_runs.finished_at, 'id', task_runs.id, 'name', task_runs.name, 'outputUri', task_runs.output_uri, 'progress', task_runs.progress, 'requestSha256', task_runs.request_sha256, 'resourceId', task_runs.resource_id, 'retryOf', task_runs.retry_of, 'revision', task_runs.revision, 'startedAt', task_runs.started_at, 'status', task_runs.status, 'statusMessage', task_runs.status_message, 'storageBackendId', task_runs.storage_backend_id, 'type', task_runs.run_type, 'updatedAt', task_runs.updated_at)))
                END
            END || jsonb_build_object('execution', (COALESCE(((task_runs.details_json)::jsonb -> 'execution'::text), '{}'::jsonb) || jsonb_strip_nulls(jsonb_build_object('nextPollAt', task_runs.next_poll_at)))))
            ELSE
            CASE
                WHEN ((jsonb_typeof(((task_runs.details_json)::jsonb -> 'config'::text)) = 'object'::text) OR (task_runs.dataset_id IS NOT NULL) OR (task_runs.definition_id IS NOT NULL) OR (task_runs.output_dataset_id IS NOT NULL) OR (task_runs.source_dataset_id IS NOT NULL) OR (task_runs.node_key IS NOT NULL) OR (task_runs.parent_run_id IS NOT NULL)) THEN (
                CASE
                    WHEN ((jsonb_typeof(((task_runs.details_json)::jsonb -> 'binding'::text)) = 'object'::text) OR (task_runs.workflow_resource_id IS NOT NULL) OR (task_runs.workflow_source_id IS NOT NULL)) THEN (((task_runs.details_json)::jsonb || jsonb_strip_nulls(jsonb_build_object('attempt', task_runs.attempt, 'createdAt', task_runs.created_at, 'definitionId', task_runs.workflow_definition_id, 'finishedAt', task_runs.finished_at, 'id', task_runs.id, 'name', task_runs.name, 'outputUri', task_runs.output_uri, 'progress', task_runs.progress, 'requestSha256', task_runs.request_sha256, 'resourceId', task_runs.resource_id, 'retryOf', task_runs.retry_of, 'revision', task_runs.revision, 'startedAt', task_runs.started_at, 'status', task_runs.status, 'statusMessage', task_runs.status_message, 'storageBackendId', task_runs.storage_backend_id, 'type', task_runs.run_type, 'updatedAt', task_runs.updated_at))) || jsonb_build_object('binding', (COALESCE(((task_runs.details_json)::jsonb -> 'binding'::text), '{}'::jsonb) || jsonb_strip_nulls(jsonb_build_object('resourceId', task_runs.workflow_resource_id, 'sourceDatasetId', task_runs.workflow_source_id)))))
                    ELSE ((task_runs.details_json)::jsonb || jsonb_strip_nulls(jsonb_build_object('attempt', task_runs.attempt, 'createdAt', task_runs.created_at, 'definitionId', task_runs.workflow_definition_id, 'finishedAt', task_runs.finished_at, 'id', task_runs.id, 'name', task_runs.name, 'outputUri', task_runs.output_uri, 'progress', task_runs.progress, 'requestSha256', task_runs.request_sha256, 'resourceId', task_runs.resource_id, 'retryOf', task_runs.retry_of, 'revision', task_runs.revision, 'startedAt', task_runs.started_at, 'status', task_runs.status, 'statusMessage', task_runs.status_message, 'storageBackendId', task_runs.storage_backend_id, 'type', task_runs.run_type, 'updatedAt', task_runs.updated_at)))
                END || jsonb_build_object('config', (COALESCE(((task_runs.details_json)::jsonb -> 'config'::text), '{}'::jsonb) || jsonb_strip_nulls(jsonb_build_object('datasetId', task_runs.dataset_id, 'definitionId', task_runs.definition_id, 'outputDatasetId', task_runs.output_dataset_id, 'sourceDatasetId', task_runs.source_dataset_id, 'workflowNodeId', task_runs.node_key, 'workflowRunId', task_runs.parent_run_id)))))
                ELSE
                CASE
                    WHEN ((jsonb_typeof(((task_runs.details_json)::jsonb -> 'binding'::text)) = 'object'::text) OR (task_runs.workflow_resource_id IS NOT NULL) OR (task_runs.workflow_source_id IS NOT NULL)) THEN (((task_runs.details_json)::jsonb || jsonb_strip_nulls(jsonb_build_object('attempt', task_runs.attempt, 'createdAt', task_runs.created_at, 'definitionId', task_runs.workflow_definition_id, 'finishedAt', task_runs.finished_at, 'id', task_runs.id, 'name', task_runs.name, 'outputUri', task_runs.output_uri, 'progress', task_runs.progress, 'requestSha256', task_runs.request_sha256, 'resourceId', task_runs.resource_id, 'retryOf', task_runs.retry_of, 'revision', task_runs.revision, 'startedAt', task_runs.started_at, 'status', task_runs.status, 'statusMessage', task_runs.status_message, 'storageBackendId', task_runs.storage_backend_id, 'type', task_runs.run_type, 'updatedAt', task_runs.updated_at))) || jsonb_build_object('binding', (COALESCE(((task_runs.details_json)::jsonb -> 'binding'::text), '{}'::jsonb) || jsonb_strip_nulls(jsonb_build_object('resourceId', task_runs.workflow_resource_id, 'sourceDatasetId', task_runs.workflow_source_id)))))
                    ELSE ((task_runs.details_json)::jsonb || jsonb_strip_nulls(jsonb_build_object('attempt', task_runs.attempt, 'createdAt', task_runs.created_at, 'definitionId', task_runs.workflow_definition_id, 'finishedAt', task_runs.finished_at, 'id', task_runs.id, 'name', task_runs.name, 'outputUri', task_runs.output_uri, 'progress', task_runs.progress, 'requestSha256', task_runs.request_sha256, 'resourceId', task_runs.resource_id, 'retryOf', task_runs.retry_of, 'revision', task_runs.revision, 'startedAt', task_runs.started_at, 'status', task_runs.status, 'statusMessage', task_runs.status_message, 'storageBackendId', task_runs.storage_backend_id, 'type', task_runs.run_type, 'updatedAt', task_runs.updated_at)))
                END
            END
        END)::text AS payload_json,
    task_runs.created_at,
    task_runs.updated_at
   FROM task_runs;

CREATE TABLE workflows (
    id text NOT NULL,
    kind text NOT NULL,
    center_id text NOT NULL,
    external_key text,
    created_at text NOT NULL,
    updated_at text NOT NULL,
    revision bigint NOT NULL,
    details_json text NOT NULL,
    name text,
    logical_id text,
    origin_domain text,
    version_number bigint,
    previous_version_id text,
    draft_id text,
    source_draft_revision bigint,
    code_sha256 text,
    bundle_digest text,
    base_definition_id text,
    base_run_id text,
    source_dataset_id text,
    resource_id text,
    CONSTRAINT workflows_check1 CHECK (((revision >= 0) AND ((revision >= 1) OR (kind = 'assistant_session'::text)))),
    CONSTRAINT workflows_check2 CHECK ((((kind = ANY (ARRAY['workflow_draft'::text, 'workflow_definition'::text])) AND (center_id = 'workflows'::text)) OR ((kind = 'data_pipeline'::text) AND (center_id = 'data'::text)))),
    CONSTRAINT workflows_check3 CHECK (((kind = 'workflow_definition'::text) OR (version_number IS NULL))),
    CONSTRAINT workflows_details_json_check CHECK ((jsonb_typeof((details_json)::jsonb) = 'object'::text)),
    CONSTRAINT workflows_details_json_check1 CHECK ((((details_json)::jsonb #> '{name}'::text[]) IS NULL)),
    CONSTRAINT workflows_details_json_check10 CHECK ((((details_json)::jsonb #> '{baseDefinitionId}'::text[]) IS NULL)),
    CONSTRAINT workflows_details_json_check11 CHECK ((((details_json)::jsonb #> '{baseRunId}'::text[]) IS NULL)),
    CONSTRAINT workflows_details_json_check12 CHECK ((((details_json)::jsonb #> '{sourceDatasetId}'::text[]) IS NULL)),
    CONSTRAINT workflows_details_json_check13 CHECK ((((details_json)::jsonb #> '{resourceId}'::text[]) IS NULL)),
    CONSTRAINT workflows_details_json_check14 CHECK ((NOT ((details_json)::jsonb ? 'createdAt'::text))),
    CONSTRAINT workflows_details_json_check15 CHECK ((NOT ((details_json)::jsonb ? 'updatedAt'::text))),
    CONSTRAINT workflows_details_json_check16 CHECK ((NOT ((details_json)::jsonb ? 'revision'::text))),
    CONSTRAINT workflows_details_json_check17 CHECK ((NOT ((details_json)::jsonb ? 'id'::text))),
    CONSTRAINT workflows_details_json_check2 CHECK ((((details_json)::jsonb #> '{logicalId}'::text[]) IS NULL)),
    CONSTRAINT workflows_details_json_check3 CHECK ((((details_json)::jsonb #> '{originCenter}'::text[]) IS NULL)),
    CONSTRAINT workflows_details_json_check4 CHECK ((((details_json)::jsonb #> '{versionNumber}'::text[]) IS NULL)),
    CONSTRAINT workflows_details_json_check5 CHECK ((((details_json)::jsonb #> '{previousVersionId}'::text[]) IS NULL)),
    CONSTRAINT workflows_details_json_check6 CHECK ((((details_json)::jsonb #> '{draftId}'::text[]) IS NULL)),
    CONSTRAINT workflows_details_json_check7 CHECK ((((details_json)::jsonb #> '{draftRevision}'::text[]) IS NULL)),
    CONSTRAINT workflows_details_json_check8 CHECK ((((details_json)::jsonb #> '{codeSha256}'::text[]) IS NULL)),
    CONSTRAINT workflows_details_json_check9 CHECK ((((details_json)::jsonb #> '{bundleDigest}'::text[]) IS NULL)),
    CONSTRAINT workflows_source_draft_revision_check CHECK (((source_draft_revision IS NULL) OR (source_draft_revision >= 1))),
    CONSTRAINT workflows_version_number_check CHECK (((version_number IS NULL) OR (version_number >= 1)))
);

CREATE VIEW v2_workflows_records AS
 SELECT workflows.id,
    workflows.kind,
    workflows.center_id,
    workflows.external_key,
    (((workflows.details_json)::jsonb || jsonb_strip_nulls(jsonb_build_object('baseDefinitionId', workflows.base_definition_id, 'baseRunId', workflows.base_run_id, 'bundleDigest', workflows.bundle_digest, 'codeSha256', workflows.code_sha256, 'createdAt', workflows.created_at, 'draftId', workflows.draft_id, 'draftRevision', workflows.source_draft_revision, 'id', workflows.id, 'logicalId', workflows.logical_id, 'name', workflows.name, 'originCenter', workflows.origin_domain, 'previousVersionId', workflows.previous_version_id, 'resourceId', workflows.resource_id, 'revision',
        CASE
            WHEN (workflows.kind = 'workflow_definition'::text) THEN workflows.version_number
            ELSE workflows.revision
        END, 'sourceDatasetId', workflows.source_dataset_id, 'updatedAt', workflows.updated_at))))::text AS payload_json,
    workflows.created_at,
    workflows.updated_at
   FROM workflows;

CREATE VIEW entity_records AS
 SELECT v2_compute_resources_records.id,
    v2_compute_resources_records.kind,
    v2_compute_resources_records.center_id,
    v2_compute_resources_records.external_key,
    v2_compute_resources_records.payload_json,
    v2_compute_resources_records.created_at,
    v2_compute_resources_records.updated_at
   FROM v2_compute_resources_records
UNION ALL
 SELECT v2_storage_backends_records.id,
    v2_storage_backends_records.kind,
    v2_storage_backends_records.center_id,
    v2_storage_backends_records.external_key,
    v2_storage_backends_records.payload_json,
    v2_storage_backends_records.created_at,
    v2_storage_backends_records.updated_at
   FROM v2_storage_backends_records
UNION ALL
 SELECT v2_policy_versions_records.id,
    v2_policy_versions_records.kind,
    v2_policy_versions_records.center_id,
    v2_policy_versions_records.external_key,
    v2_policy_versions_records.payload_json,
    v2_policy_versions_records.created_at,
    v2_policy_versions_records.updated_at
   FROM v2_policy_versions_records
UNION ALL
 SELECT v2_task_runs_records.id,
    v2_task_runs_records.kind,
    v2_task_runs_records.center_id,
    v2_task_runs_records.external_key,
    v2_task_runs_records.payload_json,
    v2_task_runs_records.created_at,
    v2_task_runs_records.updated_at
   FROM v2_task_runs_records
UNION ALL
 SELECT v2_workflows_records.id,
    v2_workflows_records.kind,
    v2_workflows_records.center_id,
    v2_workflows_records.external_key,
    v2_workflows_records.payload_json,
    v2_workflows_records.created_at,
    v2_workflows_records.updated_at
   FROM v2_workflows_records
UNION ALL
 SELECT v2_activity_log_records.id,
    v2_activity_log_records.kind,
    v2_activity_log_records.center_id,
    v2_activity_log_records.external_key,
    v2_activity_log_records.payload_json,
    v2_activity_log_records.created_at,
    v2_activity_log_records.updated_at
   FROM v2_activity_log_records;

CREATE TABLE platform_settings (
    key text NOT NULL,
    value_json text NOT NULL,
    updated_at text NOT NULL,
    CONSTRAINT platform_settings_key_check CHECK ((key = ANY (ARRAY['setting-execution-runtime'::text, 'setting-plugins'::text, 'setting-assistant-runtime'::text]))),
    CONSTRAINT platform_settings_value_json_check CHECK (((jsonb_typeof((value_json)::jsonb) = 'object'::text) AND (((value_json)::jsonb -> 'id'::text) IS NULL) AND (((value_json)::jsonb -> 'updatedAt'::text) IS NULL)))
);

ALTER TABLE ONLY activity_log
    ADD CONSTRAINT activity_log_pkey PRIMARY KEY (id);

ALTER TABLE ONLY asset_versions
    ADD CONSTRAINT asset_versions_external_key_key UNIQUE (external_key);

ALTER TABLE ONLY asset_versions
    ADD CONSTRAINT asset_versions_name_version_key UNIQUE (name, version);

ALTER TABLE ONLY asset_versions
    ADD CONSTRAINT asset_versions_pkey PRIMARY KEY (id);

ALTER TABLE ONLY compute_resources
    ADD CONSTRAINT compute_resources_external_key_key UNIQUE (external_key);

ALTER TABLE ONLY compute_resources
    ADD CONSTRAINT compute_resources_pkey PRIMARY KEY (id);

ALTER TABLE ONLY dataset_versions
    ADD CONSTRAINT dataset_versions_external_key_key1 UNIQUE (external_key);

ALTER TABLE ONLY dataset_versions
    ADD CONSTRAINT dataset_versions_pkey1 PRIMARY KEY (id);

ALTER TABLE ONLY platform_settings
    ADD CONSTRAINT platform_settings_pkey PRIMARY KEY (key);

ALTER TABLE ONLY policy_versions
    ADD CONSTRAINT policy_versions_external_key_key UNIQUE (external_key);

ALTER TABLE ONLY policy_versions
    ADD CONSTRAINT policy_versions_pkey PRIMARY KEY (id);

ALTER TABLE ONLY storage_backends
    ADD CONSTRAINT storage_backends_external_key_key UNIQUE (external_key);

ALTER TABLE ONLY storage_backends
    ADD CONSTRAINT storage_backends_pkey PRIMARY KEY (id);

ALTER TABLE ONLY task_runs
    ADD CONSTRAINT task_runs_external_key_key UNIQUE (external_key);

ALTER TABLE ONLY task_runs
    ADD CONSTRAINT task_runs_pkey PRIMARY KEY (id);

ALTER TABLE ONLY workflows
    ADD CONSTRAINT workflows_external_key_key UNIQUE (external_key);

ALTER TABLE ONLY workflows
    ADD CONSTRAINT workflows_pkey PRIMARY KEY (id);

CREATE UNIQUE INDEX dataset_active_name_version ON dataset_versions USING btree (name, version) WHERE (deleted_at IS NULL);

CREATE UNIQUE INDEX dataset_legacy_deleted_ref ON dataset_versions USING btree (legacy_deleted_ref) WHERE (legacy_deleted_ref IS NOT NULL);

CREATE INDEX dataset_lineage_pending ON dataset_versions USING btree (id) WHERE (lineage_pending IS NOT NULL);

CREATE INDEX idx_activity_domain ON activity_log USING btree (domain, created_at);

CREATE INDEX idx_assets_discovery ON asset_versions USING btree (asset_type, lifecycle, native_format, updated_at);

CREATE INDEX idx_assets_updated ON asset_versions USING btree (updated_at, id);

CREATE INDEX idx_dataset_episode_count ON dataset_versions USING btree ((((metadata_json #>> '{attributes,statistics,episodeCount}'::text[]))::bigint));

CREATE INDEX idx_dataset_lifecycle_updated ON dataset_versions USING btree (lifecycle, updated_at, id);

CREATE INDEX idx_dataset_storage ON dataset_versions USING btree (storage_backend_id);

CREATE INDEX idx_dataset_tags_gin ON dataset_versions USING gin (tags_json);

CREATE INDEX idx_dataset_versions_updated ON dataset_versions USING btree (updated_at, id);

CREATE INDEX idx_run_dataset ON task_runs USING btree (dataset_id);

CREATE INDEX idx_run_definition ON task_runs USING btree (definition_id, created_at);

CREATE INDEX idx_run_output ON task_runs USING btree (output_dataset_id);

CREATE INDEX idx_run_parent ON task_runs USING btree (parent_run_id, node_key);

CREATE INDEX idx_run_poll ON task_runs USING btree (kind, status, next_poll_at);

CREATE INDEX idx_run_source ON task_runs USING btree (source_dataset_id);

CREATE UNIQUE INDEX idx_single_default_storage ON storage_backends USING btree (is_default) WHERE (is_default = 1);

CREATE INDEX idx_v2_compute_resources_updated ON compute_resources USING btree (center_id, updated_at, id);

CREATE INDEX idx_v2_policy_versions_updated ON policy_versions USING btree (center_id, updated_at, id);

CREATE INDEX idx_v2_storage_backends_updated ON storage_backends USING btree (center_id, updated_at, id);

CREATE INDEX idx_v2_task_runs_updated ON task_runs USING btree (center_id, updated_at, id);

CREATE INDEX idx_v2_workflows_updated ON workflows USING btree (center_id, updated_at, id);

CREATE UNIQUE INDEX idx_workflow_draft_version ON workflows USING btree (draft_id, source_draft_revision) WHERE ((kind = 'workflow_definition'::text) AND (draft_id IS NOT NULL));

CREATE INDEX idx_workflow_run_source ON task_runs USING btree (workflow_source_id, updated_at);

CREATE UNIQUE INDEX idx_workflow_version ON workflows USING btree (logical_id, version_number) WHERE (kind = 'workflow_definition'::text);
