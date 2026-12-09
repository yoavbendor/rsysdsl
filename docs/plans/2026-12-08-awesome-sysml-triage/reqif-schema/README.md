ReqIF 1.2 XSD (OMG) with its XHTML modules, as shipped in the Apache-2.0 PyPI package `reqif` 0.1.1.
Patched for offline validation: the `xml` namespace imports had `schemaLocation=""`, which xmllint rejects as a self-import. They now point at the minimal local `xml.xsd`.
Validate: `xmllint --noout --nonet --schema reqif.xsd file.reqif`
