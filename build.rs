fn main() {
    println!("cargo:rerun-if-changed=src/orbit.cpp");
    cc::Build::new()
        .cpp(true)
        .std("c++17")
        .opt_level(3)
        .flag_if_supported("-ffast-math")
        .file("src/orbit.cpp")
        .compile("ccx_orbit");
}
