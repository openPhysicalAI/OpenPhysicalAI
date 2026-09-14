# Deployment and credential boundaries

OpenPhysicalAI is designed for a trusted single-user machine. Both the API and Web server bind to loopback by default. The API checks browser origins to limit cross-site writes. Team or network deployments require authentication, authorization, TLS, network controls, and isolation for execution resources.

- Supply object storage, SSH, Kubernetes, and database credentials through protected environment variables or local files. Restrict file permissions and rotate shared credentials. SQL stores references to credentials.
- Use trusted compute resources, execution images, and Python interpreters. Scope Kubernetes and object storage permissions to the needs of each task.
- Protect workspace backups. Databases, module configurations, Agent conversations, logs, and object references can contain private information. Use the source packaging process for distribution.
- Report security issues privately through the maintainer's contact channel. Include the affected version, reproduction conditions, and the minimum redacted diagnostic information needed.

[Maintainer guide](docs/DEVELOPMENT-HANDOFF.md) · [Remote execution](docs/remote-execution.md)
