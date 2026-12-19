use std::io::Cursor;

use molviz_core::CalcResult;
#[cfg(any(feature = "orca", feature = "gaussian"))]
use molviz_core::SummaryEntry;

#[cfg(feature = "gaussian")]
const GAUSSIAN: &str = include_str!("data/water-opt-freq.gaussian.log");
#[cfg(feature = "orca")]
const ORCA: &str = include_str!("data/water-opt-freq.orca.out");

fn open(text: &str) -> CalcResult {
    molviz_io::open(Box::new(Cursor::new(text.as_bytes().to_vec()))).unwrap()
}

#[cfg(any(feature = "orca", feature = "gaussian"))]
fn entry<'a>(result: &'a CalcResult, label: &str) -> &'a SummaryEntry {
    result.summary.iter().flat_map(|b| &b.entries).find(|e| e.label == label).unwrap()
}

#[cfg(any(feature = "orca", feature = "gaussian"))]
fn check_references(result: &mut CalcResult, original: &str) {
    for block in &result.summary {
        assert!(!block.entries.is_empty());
        assert_eq!(block.source.start_line, block.entries.iter().map(|e| e.source.start_line).min().unwrap());
        assert_eq!(block.source.end_line, block.entries.iter().map(|e| e.source.end_line).max().unwrap());
        for entry in &block.entries {
            let span = entry.source;
            assert!(span.start_line > 0 && span.end_line >= span.start_line);
            let expected = original.split_inclusive('\n').skip((span.start_line - 1) as usize)
                .take((span.end_line - span.start_line + 1) as usize).collect::<String>();
            let actual = result.source.as_mut().unwrap().read_lines(span.start_line, (span.end_line - span.start_line + 1) as usize).unwrap();
            assert_eq!(actual.text, expected, "{}", entry.label);
            // Multiline routes are the only normalized multi-line values.
            if span.start_line == span.end_line {
                assert!(actual.text.contains(&entry.value), "{}: {} not in {:?}", entry.label, entry.value, actual.text);
            }
        }
    }
}

#[cfg(feature = "gaussian")]
#[test]
fn gaussian_final_energies_per_job_and_thermochemistry_have_exact_provenance() {
    let thermo = " Zero-point correction=                           0.021234 (Hartree/Particle)\n\
                  Thermal correction to Energy=                    0.024000\n\
                  Thermal correction to Enthalpy=                  0.024944\n\
                  Thermal correction to Gibbs Free Energy=         0.001234\n\
                  Sum of electronic and zero-point Energies=     -76.305430\n\
                  Sum of electronic and thermal Energies=        -76.302664\n\
                  Sum of electronic and thermal Enthalpies=      -76.301720\n\
                  Sum of electronic and thermal Free Energies=   -76.325430\n";
    let at = GAUSSIAN.rfind(" Normal termination").unwrap();
    let text = format!("{}{thermo}{}", &GAUSSIAN[..at], &GAUSSIAN[at..])
        .replace("#p B3LYP/def2SVP opt\n", "#p B3LYP/def2SVP opt\n   scf=tight\n")
        .replace('\n', "\r\n");
    let mut result = open(&text);
    let energies: Vec<_> = result.summary.iter().flat_map(|b| &b.entries)
        .filter(|e| e.label == "Final SCF energy").collect();
    assert_eq!(energies.len(), 2);
    assert_eq!(energies[0].value, "-76.3266639955");
    assert_eq!(energies[1].value, "-76.3266640524");
    assert_eq!(energies[0].source.start_line, text.lines().position(|l| l.contains("-76.3266639955")).unwrap() as u64 + 1);
    assert_eq!(entry(&result, "Thermal correction to Enthalpy").value, "0.024944");
    assert_eq!(entry(&result, "Sum of electronic and thermal Free Energies").unit, "hartree");
    assert_eq!(entry(&result, "Temperature").value, "298.150");
    assert_eq!(entry(&result, "Pressure").unit, "atm");
    assert_eq!(entry(&result, "Charge").value, "0");
    assert_eq!(entry(&result, "Multiplicity").value, "1");
    let route = entry(&result, "Route");
    assert_eq!(route.source.end_line, route.source.start_line + 1);
    assert_eq!(route.value, "#p B3LYP/def2SVP opt scf=tight");
    check_references(&mut result, &text);
}

#[cfg(feature = "orca")]
#[test]
fn orca_thermochemistry_metadata_and_final_energy() {
    let thermo = "THERMOCHEMISTRY AT 298.15K\n\
                  Temperature         ... 298.15 K\n\
                  Pressure            ... 1.00 atm\n\
                  Electronic energy   ... -76.3266640524 Eh\n\
                  Zero point energy   ... 0.021234 Eh 13.324 kcal/mol\n\
                  Thermal vibrational correction ... 0.000100 Eh\n\
                  Thermal rotational correction ... 0.001416 Eh\n\
                  Thermal translational correction ... 0.001416 Eh\n\
                  Total thermal energy ... -76.302498 Eh\n\
                  Thermal Enthalpy correction ... 0.000944 Eh\n\
                  Total Enthalpy ... -76.301554 Eh\n\
                  Final entropy term ... 0.020000 Eh\n\
                  Final Gibbs free energy ... -76.321554 Eh\n\
                  G-E(el) ... 0.005110 Eh\n";
    let text = ORCA.replace("                             ****ORCA TERMINATED", &format!("{thermo}                             ****ORCA TERMINATED"));
    let mut result = open(&text);
    assert_eq!(entry(&result, "Final single point energy").value, "-76.326664052400");
    assert_eq!(entry(&result, "Zero point energy").value, "0.021234");
    assert_eq!(entry(&result, "Final Gibbs free energy").unit, "hartree");
    assert_eq!(entry(&result, "Charge").value, "0");
    assert!(entry(&result, "Keywords").value.contains("B3LYP"));
    assert_eq!(entry(&result, "Termination").value, "ORCA TERMINATED NORMALLY");
    check_references(&mut result, &text);
}

#[cfg(feature = "gaussian")]
#[test]
fn gaussian_raman_activities_coexist_with_ir_and_missing_values_stay_unknown() {
    let text = GAUSSIAN.replace("  Atom  AN", " Raman Activ --     1.2345     0.0000     ********\n  Atom  AN");
    let result = open(&text);
    let modes = &result.vibrations().next().unwrap().modes;
    assert_eq!(modes.iter().map(|m| m.raman_activity).collect::<Vec<_>>(), [Some(1.2345), Some(0.0), None]);
    assert_eq!(modes[0].ir_intensity, Some(62.3929));
    assert!(open(GAUSSIAN).vibrations().next().unwrap().modes.iter().all(|m| m.raman_activity.is_none()));
}

#[cfg(feature = "orca")]
#[test]
fn orca_raman_uses_original_mode_numbers_not_filtered_indices() {
    let block = "RAMAN SPECTRUM\n-------------\n\n Mode freq Activity Depolarization\n      cm**-1 A**4/amu\n------------------------------------\n\
                   1: 0.00 999.0 0.0\n\
                   6: 1638.48 1.23 0.2\n\
                   8: 3949.16 5.67 0.1\n\n";
    let text = ORCA.replace("* The epsilon", &format!("{block}* The epsilon"));
    let result = open(&text);
    let modes = &result.vibrations().next().unwrap().modes;
    assert_eq!(modes.iter().map(|m| m.raman_activity).collect::<Vec<_>>(), [Some(1.23), None, Some(5.67)]);
    assert_eq!(modes[0].ir_intensity, Some(62.39));
    assert!(open(ORCA).vibrations().next().unwrap().modes.iter().all(|m| m.raman_activity.is_none()));
}

#[cfg(feature = "orca")]
#[test]
fn orca_compound_jobs_keep_their_own_final_energies() {
    let text = ORCA.replace("|  1> !", "JOB NUMBER 1\n|  1> !")
        + "JOB NUMBER 2\nFINAL SINGLE POINT ENERGY -75.000000\n";
    let result = open(&text);
    let blocks: Vec<_> = result.summary.iter().filter(|b| b.title.ends_with("Final energy")).collect();
    assert_eq!(blocks.len(), 2);
    assert!(blocks[0].title.starts_with("Job 1"));
    assert!(blocks[1].title.starts_with("Job 2"));
    assert_eq!(blocks[0].entries[0].value, "-76.326664052400");
    assert_eq!(blocks[1].entries[0].value, "-75.000000");
}

#[test]
fn original_xyz_source_can_be_interleaved_with_lazy_frame_reads() {
    let text = "1\r\nfirst original comment\r\nH 0 0 0 extra\r\n1\r\nsecond\r\nH 1 2 3\r\n";
    let mut result = open(text);
    assert_eq!(result.trajectory.num_frames(), 2);
    assert_eq!(result.trajectory.read_frame(1).unwrap().positions[0], [1.0, 2.0, 3.0]);
    assert_eq!(result.source.as_mut().unwrap().read_lines(1, 100).unwrap().text, text);
    assert_eq!(result.trajectory.read_frame(0).unwrap().positions[0], [0.0; 3]);
    assert_eq!(result.source.as_mut().unwrap().read_lines(5, 1).unwrap().text, "second\r\n");
    assert_eq!(result.trajectory.read_frame(1).unwrap().positions[0], [1.0, 2.0, 3.0]);
}
