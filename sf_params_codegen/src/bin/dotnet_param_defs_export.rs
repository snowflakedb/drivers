use std::process::ExitCode;

fn main() -> ExitCode {
    match sf_params_codegen::dotnet::generate(sf_params_spec::registry().all_params()) {
        Ok(json) => {
            print!("{json}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}
