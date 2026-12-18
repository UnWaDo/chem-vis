/// A chemical element by atomic number; 0 means unknown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Element(pub u8);

struct ElementData {
    symbol: &'static str,
    /// Covalent radius, Cordero et al. 2008 (low-spin values for Mn, Fe, Co), angstroms.
    covalent: f32,
    /// Van der Waals radius, Bondi with Mantina additions, 2.0 where unknown, angstroms.
    vdw: f32,
    /// Jmol colour, 0xRRGGBB.
    color: u32,
}

const fn e(symbol: &'static str, covalent: f32, vdw: f32, color: u32) -> ElementData {
    ElementData {
        symbol,
        covalent,
        vdw,
        color,
    }
}

#[rustfmt::skip]
static TABLE: [ElementData; 119] = [
    e("X",  0.70, 1.50, 0xFF1493),
    e("H",  0.31, 1.20, 0xFFFFFF), e("He", 0.28, 1.40, 0xD9FFFF),
    e("Li", 1.28, 1.82, 0xCC80FF), e("Be", 0.96, 1.53, 0xC2FF00), e("B",  0.84, 1.92, 0xFFB5B5),
    e("C",  0.76, 1.70, 0x909090), e("N",  0.71, 1.55, 0x3050F8), e("O",  0.66, 1.52, 0xFF0D0D),
    e("F",  0.57, 1.47, 0x90E050), e("Ne", 0.58, 1.54, 0xB3E3F5),
    e("Na", 1.66, 2.27, 0xAB5CF2), e("Mg", 1.41, 1.73, 0x8AFF00), e("Al", 1.21, 1.84, 0xBFA6A6),
    e("Si", 1.11, 2.10, 0xF0C8A0), e("P",  1.07, 1.80, 0xFF8000), e("S",  1.05, 1.80, 0xFFFF30),
    e("Cl", 1.02, 1.75, 0x1FF01F), e("Ar", 1.06, 1.88, 0x80D1E3),
    e("K",  2.03, 2.75, 0x8F40D4), e("Ca", 1.76, 2.31, 0x3DFF00), e("Sc", 1.70, 2.00, 0xE6E6E6),
    e("Ti", 1.60, 2.00, 0xBFC2C7), e("V",  1.53, 2.00, 0xA6A6AB), e("Cr", 1.39, 2.00, 0x8A99C7),
    e("Mn", 1.39, 2.00, 0x9C7AC7), e("Fe", 1.32, 2.00, 0xE06633), e("Co", 1.26, 2.00, 0xF090A0),
    e("Ni", 1.24, 1.63, 0x50D050), e("Cu", 1.32, 1.40, 0xC88033), e("Zn", 1.22, 1.39, 0x7D80B0),
    e("Ga", 1.22, 1.87, 0xC28F8F), e("Ge", 1.20, 2.11, 0x668F8F), e("As", 1.19, 1.85, 0xBD80E3),
    e("Se", 1.20, 1.90, 0xFFA100), e("Br", 1.20, 1.85, 0xA62929), e("Kr", 1.16, 2.02, 0x5CB8D1),
    e("Rb", 2.20, 3.03, 0x702EB0), e("Sr", 1.95, 2.49, 0x00FF00), e("Y",  1.90, 2.00, 0x94FFFF),
    e("Zr", 1.75, 2.00, 0x94E0E0), e("Nb", 1.64, 2.00, 0x73C2C9), e("Mo", 1.54, 2.00, 0x54B5B5),
    e("Tc", 1.47, 2.00, 0x3B9E9E), e("Ru", 1.46, 2.00, 0x248F8F), e("Rh", 1.42, 2.00, 0x0A7D8C),
    e("Pd", 1.39, 1.63, 0x006985), e("Ag", 1.45, 1.72, 0xC0C0C0), e("Cd", 1.44, 1.58, 0xFFD98F),
    e("In", 1.42, 1.93, 0xA67573), e("Sn", 1.39, 2.17, 0x668080), e("Sb", 1.39, 2.06, 0x9E63B5),
    e("Te", 1.38, 2.06, 0xD47A00), e("I",  1.39, 1.98, 0x940094), e("Xe", 1.40, 2.16, 0x429EB0),
    e("Cs", 2.44, 3.43, 0x57178F), e("Ba", 2.15, 2.68, 0x00C900), e("La", 2.07, 2.00, 0x70D4FF),
    e("Ce", 2.04, 2.00, 0xFFFFC7), e("Pr", 2.03, 2.00, 0xD9FFC7), e("Nd", 2.01, 2.00, 0xC7FFC7),
    e("Pm", 1.99, 2.00, 0xA3FFC7), e("Sm", 1.98, 2.00, 0x8FFFC7), e("Eu", 1.98, 2.00, 0x61FFC7),
    e("Gd", 1.96, 2.00, 0x45FFC7), e("Tb", 1.94, 2.00, 0x30FFC7), e("Dy", 1.92, 2.00, 0x1FFFC7),
    e("Ho", 1.92, 2.00, 0x00FF9C), e("Er", 1.89, 2.00, 0x00E675), e("Tm", 1.90, 2.00, 0x00D452),
    e("Yb", 1.87, 2.00, 0x00BF38), e("Lu", 1.87, 2.00, 0x00AB24), e("Hf", 1.75, 2.00, 0x4DC2FF),
    e("Ta", 1.70, 2.00, 0x4DA6FF), e("W",  1.62, 2.00, 0x2194D6), e("Re", 1.51, 2.00, 0x267DAB),
    e("Os", 1.44, 2.00, 0x266696), e("Ir", 1.41, 2.00, 0x175487), e("Pt", 1.36, 1.75, 0xD0D0E0),
    e("Au", 1.36, 1.66, 0xFFD123), e("Hg", 1.32, 1.55, 0xB8B8D0), e("Tl", 1.45, 1.96, 0xA6544D),
    e("Pb", 1.46, 2.02, 0x575961), e("Bi", 1.48, 2.07, 0x9E4FB5), e("Po", 1.40, 2.00, 0xAB5C00),
    e("At", 1.50, 2.00, 0x754F45), e("Rn", 1.50, 2.00, 0x428296), e("Fr", 2.60, 2.00, 0x420066),
    e("Ra", 2.21, 2.00, 0x007D00), e("Ac", 2.15, 2.00, 0x70ABFA), e("Th", 2.06, 2.00, 0x00BAFF),
    e("Pa", 2.00, 2.00, 0x00A1FF), e("U",  1.96, 1.86, 0x008FFF), e("Np", 1.90, 2.00, 0x0080FF),
    e("Pu", 1.87, 2.00, 0x006BFF), e("Am", 1.80, 2.00, 0x545CF2), e("Cm", 1.69, 2.00, 0x785CE3),
    // Bk–Og: estimated single-bond radii as used by mctc-lib (Pyykkö and Atsumi).
    // Use the existing unknown-vdW fallback for these elements.
    e("Bk", 1.51, 2.00, 0x8A4FE3), e("Cf", 1.51, 2.00, 0xA136D4), e("Es", 1.48, 2.00, 0xB31FD4),
    e("Fm", 1.50, 2.00, 0xB31FBA), e("Md", 1.56, 2.00, 0xB30DA6), e("No", 1.58, 2.00, 0xBD0D87),
    e("Lr", 1.45, 2.00, 0xC70066), e("Rf", 1.41, 2.00, 0xCC0059), e("Db", 1.34, 2.00, 0xD1004F),
    e("Sg", 1.29, 2.00, 0xD90045), e("Bh", 1.27, 2.00, 0xE00038), e("Hs", 1.21, 2.00, 0xE6002E),
    e("Mt", 1.16, 2.00, 0xEB0026), e("Ds", 1.15, 2.00, 0xD6575D), e("Rg", 1.09, 2.00, 0xCF8246),
    e("Cn", 1.22, 2.00, 0xB98AA9), e("Nh", 1.36, 2.00, 0x998686), e("Fl", 1.43, 2.00, 0x616678),
    e("Mc", 1.46, 2.00, 0x9260BD), e("Lv", 1.58, 2.00, 0xC68045), e("Ts", 1.48, 2.00, 0x84584A),
    e("Og", 1.57, 2.00, 0x59B6DE),
];

/// Standard atomic weights, abridged; for elements without stable isotopes, that of the longest
/// lived one. In daltons, 0 for the unknown element.
#[rustfmt::skip]
static MASSES: [f32; 119] = [
    0.0,
    1.008, 4.0026,
    6.94, 9.0122, 10.81, 12.011, 14.007, 15.999, 18.998, 20.180,
    22.990, 24.305, 26.982, 28.085, 30.974, 32.06, 35.45, 39.948,
    39.098, 40.078, 44.956, 47.867, 50.942, 51.996, 54.938, 55.845, 58.933, 58.693, 63.546, 65.38,
    69.723, 72.630, 74.922, 78.971, 79.904, 83.798,
    85.468, 87.62, 88.906, 91.224, 92.906, 95.95, 98.0, 101.07, 102.91, 106.42, 107.87, 112.41,
    114.82, 118.71, 121.76, 127.60, 126.90, 131.29,
    132.91, 137.33, 138.91, 140.12, 140.91, 144.24, 145.0, 150.36, 151.96, 157.25, 158.93, 162.50,
    164.93, 167.26, 168.93, 173.05, 174.97, 178.49, 180.95, 183.84, 186.21, 190.23, 192.22, 195.08,
    196.97, 200.59, 204.38, 207.2, 208.98, 209.0, 210.0, 222.0,
    223.0, 226.0, 227.0, 232.04, 231.04, 238.03, 237.0, 244.0, 243.0, 247.0,
    // Representative mass numbers (CIAAW, radioactive elements).
    247., 251., 252., 257., 258., 259., 266., 267., 268., 269., 270.,
    271., 276., 282., 282., 285., 286., 291., 286., 293., 294., 295.,
];

impl Element {
    /// In daltons; 0 for the unknown element.
    pub fn mass(self) -> f32 {
        MASSES.get(usize::from(self.0)).copied().unwrap_or(0.0)
    }

    /// The element whose standard atomic weight is within `tolerance` daltons of `mass`, the
    /// nearest if several are.
    pub fn from_mass(mass: f32, tolerance: f32) -> Option<Element> {
        (1..MASSES.len())
            .map(|z| (z, (MASSES[z] - mass).abs()))
            .filter(|&(_, difference)| difference <= tolerance)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(z, _)| Element(z as u8))
    }

    pub const UNKNOWN: Element = Element(0);

    /// Parses a symbol in any case; a trailing atom number, as in "C12", is ignored.
    pub fn from_symbol(symbol: &str) -> Option<Element> {
        let letters = symbol.trim_end_matches(|c: char| c.is_ascii_digit());
        let mut chars = letters.chars();
        let first = chars.next()?.to_ascii_uppercase();
        let rest = chars.as_str();
        TABLE.iter().enumerate().skip(1).find_map(|(z, data)| {
            let mut expected = data.symbol.chars();
            (expected.next() == Some(first) && expected.as_str().eq_ignore_ascii_case(rest))
                .then_some(Element(z as u8))
        })
    }

    pub fn from_atomic_number(z: u32) -> Option<Element> {
        (1..TABLE.len() as u32)
            .contains(&z)
            .then_some(Element(z as u8))
    }

    fn data(self) -> &'static ElementData {
        TABLE.get(self.0 as usize).unwrap_or(&TABLE[0])
    }

    pub fn symbol(self) -> &'static str {
        self.data().symbol
    }

    pub fn covalent_radius(self) -> f32 {
        self.data().covalent
    }

    pub fn vdw_radius(self) -> f32 {
        self.data().vdw
    }

    /// sRGB colour.
    pub fn color(self) -> [u8; 3] {
        let [_, r, g, b] = self.data().color.to_be_bytes();
        [r, g, b]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_is_ordered_by_atomic_number() {
        assert_eq!(Element(6).symbol(), "C");
        assert_eq!(Element(26).symbol(), "Fe");
        assert_eq!(Element(79).symbol(), "Au");
        assert_eq!(Element(96).symbol(), "Cm");
        assert_eq!(Element(118).symbol(), "Og");
        for z in 1..=118 {
            let e = Element::from_atomic_number(z).unwrap();
            assert_eq!(Element::from_symbol(e.symbol()), Some(e));
            assert!(e.mass() > 0. && e.covalent_radius() > 0.);
        }
    }

    #[test]
    fn parses_symbols() {
        assert_eq!(Element::from_symbol("C"), Some(Element(6)));
        assert_eq!(Element::from_symbol("cl"), Some(Element(17)));
        assert_eq!(Element::from_symbol("CL"), Some(Element(17)));
        assert_eq!(Element::from_symbol("H12"), Some(Element(1)));
        assert_eq!(Element::from_symbol("Qq"), None);
        assert_eq!(Element::from_symbol("X"), None);
        assert_eq!(Element::from_symbol(""), None);
    }

    #[test]
    fn out_of_range_is_unknown() {
        assert_eq!(Element::from_atomic_number(119), None);
        assert_eq!(Element(200).symbol(), "X");
    }

    #[test]
    fn masses_line_up_with_the_elements() {
        assert_eq!(Element(1).mass(), 1.008);
        assert_eq!(Element(6).mass(), 12.011);
        assert_eq!(Element(26).mass(), 55.845);
        assert_eq!(Element(96).mass(), 247.0);
        // The weights grow with the atomic number but for a few known inversions.
        let inversions = (2..97u8)
            .filter(|&z| Element(z).mass() < Element(z - 1).mass())
            .count();
        assert_eq!(inversions, 6, "Ar/K, Co/Ni, Te/I, Th/Pa, U/Np, Pu/Am");
    }

    #[test]
    fn elements_from_masses() {
        assert_eq!(Element::from_mass(12.0107, 0.3), Some(Element(6)));
        assert_eq!(Element::from_mass(1.00794, 0.3), Some(Element(1)));
        assert_eq!(Element::from_mass(15.9994, 0.3), Some(Element(8)));
        assert_eq!(Element::from_mass(1.0, 0.3), Some(Element(1)));
        assert_eq!(Element::from_mass(5.0, 0.3), None);
    }

    #[test]
    fn color_is_rgb() {
        assert_eq!(Element(8).color(), [0xFF, 0x0D, 0x0D]);
    }
}
