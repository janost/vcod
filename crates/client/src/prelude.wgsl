// Directives for every shader that reads the tables group; WGSL takes them
// before any declaration.
enable wgpu_binding_array;
// `img` samples an image whose handle comes from a record, so a branch
// around it may differ within a quad, as a bound-texture sample can.
diagnostic(off, derivative_uniformity);
