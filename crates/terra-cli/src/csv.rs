//! Shared CSV schema for CLI fixtures and survey outputs.
//!
//! The legacy fixture comparator and the regional survey writer both depend on
//! column order. Keeping the widths and header text here makes drift a test
//! failure instead of a silently misaligned file. Parsing deliberately matches
//! the documented format: plain comma-separated fields, no quoting or escaping.

use std::io;

/// Fields in one row of a legacy Kotlin reference fixture.
pub const REFERENCE_FIELDS: usize = 29;

/// Regional survey columns, in file order.
pub const REGIONAL_COLUMNS: [&str; 12] = [
    "x_m",
    "y_m",
    "physical_bed_m",
    "macro_bed_m",
    "regional_bed_m",
    "routing_grade_m",
    "contributing_area_m2",
    "sediment_m",
    "annual_runoff_mm",
    "reach_from",
    "reach_to",
    "potential_storage",
];

/// Header line of `<scene>-regional.csv`, including the trailing newline.
pub fn regional_header() -> String {
    format!("{}\n", REGIONAL_COLUMNS.join(","))
}

/// Split one CSV line into fields. Empty fields are preserved.
pub fn split_row(line: &str) -> Vec<&str> {
    line.split(',').collect()
}

/// Validate a legacy fixture row and return its fields.
///
/// A row must have exactly [`REFERENCE_FIELDS`] fields and its first field must
/// equal the running physical-cell index. This is the same rule the comparator
/// used inline before the schema was shared.
pub fn reference_row(line: &str, index: usize) -> Result<Vec<&str>, Box<dyn std::error::Error>> {
    let fields = split_row(line);
    if fields.len() != REFERENCE_FIELDS || fields[0].parse::<usize>()? != index {
        return Err(
            io::Error::new(io::ErrorKind::InvalidData, "invalid CSV row or cell order").into(),
        );
    }
    Ok(fields)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reference_row_of(width: usize, cell: usize) -> String {
        let mut fields: Vec<String> = (0..width).map(|i| i.to_string()).collect();
        fields[0] = cell.to_string();
        fields.join(",")
    }

    #[test]
    fn reference_schema_is_29_columns_in_cell_order() {
        let row = reference_row_of(REFERENCE_FIELDS, 7);
        let fields = reference_row(&row, 7).expect("valid row");
        assert_eq!(fields.len(), 29);
        assert_eq!(fields[0], "7");
        assert_eq!(fields[13], "13");
    }

    #[test]
    fn reference_rows_reject_short_rows_misordered_cells_and_junk_indexes() {
        assert!(reference_row(&reference_row_of(28, 0), 0).is_err());
        assert!(reference_row(&reference_row_of(30, 0), 0).is_err());
        assert!(reference_row(&reference_row_of(29, 1), 0).is_err());
        assert!(reference_row(&reference_row_of(29, 0), 1).is_err());
        assert!(reference_row("cell,0,1", 0).is_err());
    }

    #[test]
    fn regional_header_matches_the_column_list() {
        assert_eq!(REGIONAL_COLUMNS.len(), 12);
        assert_eq!(
            regional_header(),
            "x_m,y_m,physical_bed_m,macro_bed_m,regional_bed_m,routing_grade_m,contributing_area_m2,sediment_m,annual_runoff_mm,reach_from,reach_to,potential_storage\n"
        );
    }

    #[test]
    fn split_row_keeps_empty_fields_and_does_not_unquote() {
        assert_eq!(split_row("a,,c,"), ["a", "", "c", ""]);
        assert_eq!(split_row("\"a,b\",c"), ["\"a", "b\"", "c"]);
    }
}
