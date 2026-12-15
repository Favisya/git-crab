ALTER TABLE namespace_package_settings
    ADD COLUMN pypi_package_requests_forwarding boolean,
    ADD COLUMN lock_pypi_package_requests_forwarding boolean NOT NULL DEFAULT false,
    ADD CHECK (NOT lock_pypi_package_requests_forwarding OR pypi_package_requests_forwarding IS NOT NULL);
