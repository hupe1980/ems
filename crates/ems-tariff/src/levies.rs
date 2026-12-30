//! Levies and taxes — the part of the bill that changes once a year.
//!
//! Everything here is in cents per kilowatt-hour and applies to imported
//! energy. The Stromsteuer and the three levies the transmission system
//! operators publish every October come from `abgaben`, each figure with its
//! provision and its source. The Konzessionsabgabe depends on the municipality
//! and the value added tax on the law, so both are defaults a supplier's price
//! sheet overrides — the only place any of this is authoritative for one
//! customer.

use std::collections::BTreeMap;

use abgaben::{ConsumerGroup, ElectricityUse};
use rust_decimal::Decimal;

/// The levies and taxes on a kilowatt-hour drawn from the grid, ct/kWh.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Levies {
    /// Stromsteuer (§ 3 StromStG; for 2027 only, § 16 Abs. 2 StromStG).
    #[cfg_attr(feature = "serde", serde(with = "rust_decimal::serde::str"))]
    pub stromsteuer: Decimal,
    /// KWKG-Umlage.
    #[cfg_attr(feature = "serde", serde(with = "rust_decimal::serde::str"))]
    pub kwkg: Decimal,
    /// § 19 StromNEV-Umlage — since 2025 the Aufschlag für besondere
    /// Netznutzung, at the rate for consumption up to 1 GWh a year.
    #[cfg_attr(
        feature = "serde",
        serde(rename = "paragraph_19_strom_nev", with = "rust_decimal::serde::str")
    )]
    pub para19: Decimal,
    /// Offshore-Netzumlage.
    #[cfg_attr(feature = "serde", serde(with = "rust_decimal::serde::str"))]
    pub offshore: Decimal,
    /// Konzessionsabgabe — depends on the municipality and the tariff type.
    #[cfg_attr(feature = "serde", serde(with = "rust_decimal::serde::str"))]
    pub konzessionsabgabe: Decimal,
    /// Value added tax, as a fraction (0.19 for the ordinary rate).
    #[cfg_attr(feature = "serde", serde(with = "rust_decimal::serde::str"))]
    pub vat_rate: Decimal,
}

/// The Konzessionsabgabe a household is charged where nothing says otherwise:
/// the ceiling for a municipality of 25 001 to 100 000 inhabitants, outside a
/// Schwachlast tariff (§ 2 Abs. 2 Nr. 1 b KAV). The other bands are 1,32, 1,99
/// and 2,39 ct/kWh, which is why the price sheet decides.
pub const KONZESSIONSABGABE_DEFAULT: Decimal = Decimal::from_parts(159, 0, 0, false, 2);

/// The ordinary rate of value added tax (§ 12 Abs. 1 UStG).
pub const VAT_DEFAULT: Decimal = Decimal::from_parts(19, 0, 0, false, 2);

impl Levies {
    /// The sum of the levies before value added tax, ct/kWh.
    #[must_use]
    pub fn sum_net(&self) -> Decimal {
        self.stromsteuer + self.kwkg + self.para19 + self.offshore + self.konzessionsabgabe
    }

    /// Apply value added tax to a net price in ct/kWh.
    #[must_use]
    pub fn gross(&self, net: Decimal) -> Decimal {
        net * (Decimal::ONE + self.vat_rate)
    }

    /// A household's levies in `year`, where that year's figures have been
    /// published.
    #[must_use]
    pub fn household(year: i32) -> Option<Self> {
        let [kwkg, offshore, para19] = abgaben::levies(year, ConsumerGroup::A).ok()?;
        let stromsteuer = abgaben::electricity_tax(year, ElectricityUse::Ordinary).ok()?;
        Some(Self {
            stromsteuer: stromsteuer.value,
            kwkg: kwkg.value,
            para19: para19.value,
            offshore: offshore.value,
            konzessionsabgabe: KONZESSIONSABGABE_DEFAULT,
            vat_rate: VAT_DEFAULT,
        })
    }

    /// The § 19 surcharge of `year`, where the operators published it under a
    /// reservation that still stands.
    #[must_use]
    pub fn reserved_para19(year: i32) -> Option<Decimal> {
        let surcharge = abgaben::grid_use_surcharge(year, ConsumerGroup::A).ok()?;
        surcharge.reservation.map(|_| surcharge.value)
    }

    /// The Stromsteuer of `year`, where the law setting it is passed but not
    /// yet promulgated.
    #[must_use]
    pub fn reserved_stromsteuer(year: i32) -> Option<Decimal> {
        let tax = abgaben::electricity_tax(year, ElectricityUse::Ordinary).ok()?;
        tax.reservation.map(|_| tax.value)
    }

    /// The figures to use in `year`, and the year they were published for:
    /// that year's, else the last published before it, else the first there
    /// are. A caller that gets a different year back is running on figures
    /// that are not that year's, and should say so.
    #[must_use]
    pub fn latest_published(year: i32) -> (i32, Self) {
        let published = Self::published();
        let (year, levies) = published
            .range(..=year)
            .next_back()
            .or_else(|| published.iter().next())
            .expect("abgaben holds at least one year");
        (*year, *levies)
    }

    /// Every published year, for a tariff that prices each quarter hour on its
    /// own year's figures.
    #[must_use]
    pub fn published() -> BTreeMap<i32, Self> {
        abgaben::LEVY_YEARS
            .filter_map(|year| Some((year, Self::household(year)?)))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal::dec;

    #[test]
    fn the_published_figures_arrive_from_abgaben() {
        // Transcribed here from the publications, so a slip upstream has to
        // be made twice to go unnoticed.
        // The 2027 Stromsteuer is the EU minimum of § 16 Abs. 2 StromStG
        // (Haushaltsbegleitgesetz 2027), BGBl. 2026 I Nr. 393.
        let published = [
            (2025, dec!(0.277), dec!(1.558), dec!(0.816), dec!(2.05)),
            (2026, dec!(0.446), dec!(1.559), dec!(0.941), dec!(2.05)),
            (2027, dec!(0.451), dec!(2.027), dec!(1.143), dec!(0.1)),
        ];
        for (year, kwkg, para19, offshore, stromsteuer) in published {
            let l = Levies::household(year).unwrap();
            assert_eq!(
                (l.kwkg, l.para19, l.offshore, l.stromsteuer),
                (kwkg, para19, offshore, stromsteuer),
                "{year}"
            );
        }
        assert_eq!(Levies::reserved_stromsteuer(2026), None);
        assert_eq!(Levies::reserved_stromsteuer(2027), None);
        let years: Vec<_> = Levies::published().into_keys().collect();
        assert!(years.windows(2).all(|w| w[1] == w[0] + 1), "{years:?}");
        assert!(years.contains(&2025) && years.contains(&2027));
    }

    #[test]
    fn the_2027_surcharge_stands_since_the_final_grid_tariffs() {
        for year in 2023..=2028 {
            assert_eq!(Levies::reserved_para19(year), None, "{year}");
        }
    }

    #[test]
    fn an_unpublished_year_is_none_and_falls_back_by_name() {
        let first = *Levies::published().keys().next().unwrap();
        let last = *Levies::published().keys().next_back().unwrap();
        assert!(Levies::household(last + 1).is_none());
        assert_eq!(Levies::latest_published(last + 1).0, last);
        assert_eq!(Levies::latest_published(2026).0, 2026);
        assert_eq!(Levies::latest_published(first - 5).0, first);
    }

    #[test]
    fn the_levies_add_up_and_take_vat() {
        let l = Levies::household(2026).unwrap();
        // 2,05 + 0,446 + 1,559 + 0,941 + 1,59.
        assert_eq!(l.sum_net(), dec!(6.586));
        assert_eq!(l.gross(l.sum_net()), dec!(7.83734));
    }

    #[test]
    fn a_customer_can_override_every_component() {
        let l = Levies {
            konzessionsabgabe: Decimal::ZERO,
            ..Levies::household(2026).unwrap()
        };
        assert_eq!(l.sum_net(), dec!(4.996));
    }
}
