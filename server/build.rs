fn main() {
    // `sqlx::migrate!` reads this folder at compile time. A new migration must cause a new build.
    println!("cargo:rerun-if-changed=migrations");
}
