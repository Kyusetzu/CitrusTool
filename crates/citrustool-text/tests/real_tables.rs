//! Opt-in: every parameter table under the projects in `CITRUSTOOL_PROJECTS_DIR` (a folder of
//! project folders). Each shows as CSV and goes back byte for byte, every cell takes a new value,
//! and a save in the project is undone byte for byte. It writes into the project, so run it on a
//! copy or an overlay, with `--release`. Prints counts only. Skipped without the variable.

use citrustool_text::plain::Encoding;
use citrustool_text::project::TextProject;
use citrustool_text::table;

#[test]
fn every_table_goes_through_csv_byte_for_byte() {
    let Some(dir) = std::env::var_os("CITRUSTOOL_PROJECTS_DIR") else {
        eprintln!("no CITRUSTOOL_PROJECTS_DIR; skipped");
        return;
    };
    for game in std::fs::read_dir(&dir).unwrap().flatten() {
        let root = game.path();
        let project = TextProject::open(&root, None).unwrap();
        let (mut tables, mut cells, mut other, mut most) = (0, 0, 0, 0);
        for path in project.plain_files() {
            let (csv, encoding, _) = project.plain(&path).unwrap();
            if encoding != Encoding::Table {
                other += 1;
                continue;
            }
            tables += 1;
            let commas = csv.matches(',').count();
            most = most.max(commas);
            let b = citrustool_archive::members::read(&root, &path)
                .unwrap_or_else(|_| std::fs::read(root.join(&path)).unwrap());
            assert_eq!(table::from_csv(&b, &csv).unwrap(), b, "{path}");
            // every cell another value, then the old ones again
            let mut new = String::new();
            for (i, line) in csv.lines().enumerate() {
                let name = line.rfind("\",").map_or(line.find(','), |at| Some(at + 1));
                let (name, rest) = line.split_at(name.unwrap());
                new.push_str(name);
                for cell in rest[1..].split(',') {
                    cells += usize::from(i > 0);
                    let next = match cell.split(' ').count() {
                        _ if i == 0 => cell.to_string(),
                        3 => "7 8 9.5".into(),
                        _ if cell == "7" => "8".into(),
                        _ => "7".into(),
                    };
                    new.push(',');
                    new.push_str(&next);
                }
                new.push('\n');
            }
            let changed = table::from_csv(&b, &new).unwrap();
            assert_eq!(table::to_csv(&changed).unwrap(), new, "{path}");
            assert_eq!(changed.len(), b.len());
            assert!(table::from_csv(&changed, &csv).unwrap() == b, "{path}");
            if tables % 8 == 1 {
                let top = root.join(path.split("::").next().unwrap());
                let before = std::fs::read(&top).unwrap();
                assert!(project.save_plain(&path, &new).unwrap());
                assert_eq!(project.plain(&path).unwrap().0, new);
                assert!(project.restore_file(&path).unwrap());
                assert!(std::fs::read(&top).unwrap() == before, "{path}");
            }
        }
        eprintln!(
            "{}: {tables} tables, {cells} cells, {most} at most, {other} other plain files",
            game.file_name().to_string_lossy()
        );
    }
}
