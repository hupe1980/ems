//! Where the sun is, and what a roof does with it.
//!
//! A photovoltaic forecast has two halves that fail differently. The geometry,
//! meaning where the sun stands over a roof in a given quarter hour, is exact and
//! deterministic and needs no internet. The weather is neither. So the geometry is
//! computed here, and a weather service's irradiance is an input on top of it. A
//! box that loses its connection keeps a clear-sky expectation instead of nothing.
//!
//! The physics is [`renewables`]'s, in its forecast grade:
//!
//! - **Sun**: NREL SPA with refraction, as the mean over the quarter hour
//!   ([`renewables::sun::position_during`]). In the slot that holds sunrise or
//!   sunset, the sun stands in the middle of the sunlit minutes and carries the
//!   sunlit share, so a slot mean is neither lost nor smeared.
//! - **Split** of the global irradiance into beam and diffuse: DIRINT, from the
//!   clearness index and how steady it is from slot to slot. Engerer2 needs a
//!   site clear sky with turbidity, which a box does not have.
//! - **Transposition** onto each plane: Perez, with a physical incidence-angle
//!   modifier.
//! - **Cell temperature**: Faiman.
//! - **DC**: PVWatts with PVWatts' DC losses (14 %).
//! - **Inverter**: the PVWatts part-load curve, then the AC clip. The planes
//!   share the inverter, so an east–west roof clips on the sum of its planes,
//!   not on each plane separately.
//!
//! # A simulated roof cannot check this model
//!
//! `hemsd`'s simulated roof calls [`PvPlant::ac_power`] as its *truth*, so the
//! reference days compare a plan with a realisation drawn from the same
//! physics. An error in that physics cancels out of every such comparison. The
//! defence is external: published models, implemented and tested against
//! pvlib in `renewables`. [`crate::residual::ResidualModel`] then corrects what
//! a real roof does differently (shade, soiling, a wrong tilt).

use ems_core::prelude::{GeoPoint, Power, Slot};
use renewables::irradiance;
use renewables::pv::{self, Grade, System, Weather};
use renewables::{Site, Surface, UtcTime, sun};

pub use renewables::sun::SunPosition;

/// Reflectance of the ground in front of the planes and the façade.
///
/// Grass, gravel or a tiled roof below, which is what transposition models
/// assume when nobody has measured the site. Of the four POA terms it matters
/// least: a 35° plane sees about 9 % of the ground. Snow would justify making it
/// a parameter, and snow is not modelled anywhere else here either.
const GROUND_ALBEDO: f64 = 0.2;

/// Wind at module height for the cell temperature, m/s.
///
/// The weather series carries no wind. A light breeze is the conservative
/// assumption: the cell runs warmer and the forecast comes out slightly low,
/// never high.
const ASSUMED_WIND_M_S: f64 = 1.0;

/// The inverter's efficiency at rated power: PVWatts' default, a fair figure
/// for a modern residential string inverter.
const INVERTER_NOMINAL_EFFICIENCY: f64 = 0.96;

/// How many planes one inverter takes.
///
/// Four covers every residential layout seen in practice (east, west, a dormer,
/// a garage). More planes than inputs on one inverter means more than one
/// inverter, which is more than one plant.
pub const MAX_PLANES: usize = 4;

/// The slots in an hour.
const HOUR: i64 = 4;

/// The sun over `at` during `slot`: the mean over the quarter hour.
///
/// An invalid location (a latitude past the poles, a NaN) puts the sun down,
/// and the roof produces nothing rather than a guess.
#[must_use]
pub fn sun_position(at: GeoPoint, slot: Slot) -> SunPosition {
    let Ok(site) = Site::new(at.latitude, at.longitude, at.altitude_m) else {
        return SunPosition::NIGHT;
    };
    let instant = |t: time::OffsetDateTime| UtcTime::from_unix(t.unix_timestamp());
    sun::position_during(site, instant(slot.start()), instant(slot.end()))
}

/// Clear-sky global horizontal irradiance after Haurwitz, W/m², as the mean over
/// the slot `sun` stands for.
///
/// No turbidity and no altitude, so it is an envelope rather than a forecast.
/// It is what the box plans with when it has no weather service.
#[must_use]
pub fn clear_sky_ghi(sun: SunPosition) -> f64 {
    irradiance::clear_sky_haurwitz(sun) * sun.sunlit_fraction.clamp(0.0, 1.0)
}

/// The light over one slot: what a roof and a window both turn into energy.
///
/// Weather services give one number, the global horizontal irradiance. What a
/// tilted plane gets depends on how much of it is beam, and the split is made
/// once, here, so the building and the roof agree on how much sun there is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sunlight {
    sun: SunPosition,
    ghi: f64,
    /// How unsteady the sky is around the slot. It splits the light more closely
    /// and may be unknown.
    stability: Option<f64>,
}

impl Sunlight {
    /// `ghi` (W/m², a slot mean) under `sun`, which is [`sun_position`] for the
    /// same slot, with nothing known of the hours around it.
    #[must_use]
    pub fn new(sun: SunPosition, ghi: f64) -> Self {
        Self {
            sun,
            ghi,
            stability: None,
        }
    }

    /// The light over `at` in `slot` where `cloud` (0 to 1) takes its share of a
    /// clear sky for the hours around it.
    #[must_use]
    pub fn under_cloud(at: GeoPoint, slot: Slot, cloud: f64) -> Self {
        let let_through = 1.0 - cloud.clamp(0.0, 1.0);
        let sky = |slot| {
            let sun = sun_position(at, slot);
            Self::new(sun, clear_sky_ghi(sun) * let_through)
        };
        sky(slot).between(Some(sky(slot.offset(-HOUR))), Some(sky(slot.offset(HOUR))))
    }

    /// The same light, told what the sky is an hour before and after it.
    ///
    /// An hour, because the split was fitted on hourly values, and the quarter
    /// hours of an hourly run differ by interpolation only.
    #[must_use]
    pub fn between(mut self, before: Option<Self>, after: Option<Self>) -> Self {
        let value = |light: Self| (light.ghi, light.sun);
        self.stability =
            irradiance::stability_index(value(self), before.map(value), after.map(value));
        self
    }

    /// The global horizontal irradiance, W/m².
    #[must_use]
    pub const fn ghi(&self) -> f64 {
        self.ghi
    }

    /// Irradiance on a vertical façade, W/m², as a slot mean: the input
    /// [`ems_core::thermal::Rc2::free_heat_kw`] wants. `azimuth_deg` is the
    /// façade's own, clockwise from north; 180 faces south.
    ///
    /// The façade is vertical rather than horizontal because the season changes
    /// the ratio between them. At 52° north a vertical south plane sees about 1.6
    /// times the horizontal irradiance at a December noon and about half of it at
    /// a June one. An aperture fitted against the horizontal would therefore be a
    /// different constant in every season.
    #[must_use]
    pub fn on_facade(&self, azimuth_deg: f64) -> f64 {
        let f = self.sun.sunlit_fraction.clamp(0.0, 1.0);
        if !self.sun.is_up() || f <= 0.0 || self.ghi.is_nan() || self.ghi <= 0.0 {
            return 0.0;
        }
        let Ok(facade) = Surface::new(90.0, azimuth_deg.rem_euclid(360.0)) else {
            return 0.0;
        };
        let components = irradiance::dirint(self.ghi / f, self.sun, self.stability);
        let total = irradiance::perez(components, self.sun, facade, GROUND_ALBEDO).total() * f;
        if total.is_finite() {
            total.max(0.0)
        } else {
            0.0
        }
    }
}

/// One plane of modules: its DC rating and which way it faces.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Plane {
    /// Installed DC power at standard test conditions.
    pub kwp_dc: Power,
    /// Tilt from horizontal, degrees: 0 is flat, 90 a wall.
    pub tilt_deg: f64,
    /// Azimuth clockwise from north, degrees: 90 east, 180 south, 270 west.
    pub azimuth_deg: f64,
}

impl Plane {
    /// A plane of `kwp_dc` at `tilt_deg` facing `azimuth_deg`.
    #[must_use]
    pub const fn new(kwp_dc: Power, tilt_deg: f64, azimuth_deg: f64) -> Self {
        Self {
            kwp_dc,
            tilt_deg,
            azimuth_deg,
        }
    }
}

/// Why a plant could not be built.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum PlantError {
    /// No planes, or more than one inverter takes.
    #[error("a PV plant has 1 to {MAX_PLANES} planes, not {0}")]
    Planes(usize),
    /// A plane's rating or geometry is out of range.
    #[error("PV plane {index}: {reason}")]
    Plane {
        /// Which plane, counted from 1.
        index: usize,
        /// What is wrong with it.
        reason: renewables::Error,
    },
    /// The inverter's AC rating is out of range.
    #[error("PV inverter: {0}")]
    Inverter(renewables::Error),
}

/// A photovoltaic plant: one inverter and one to four planes.
///
/// Validated when it is built, so every plant that exists can be evaluated.
/// It holds the planes rather than `renewables`' system, which is several
/// hundred bytes large; building the system for an evaluation costs a few
/// comparisons next to the solar position.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PvPlant {
    ac_nominal: Power,
    planes: [Plane; MAX_PLANES],
    count: usize,
}

impl PvPlant {
    /// A roof that never produces: no planes and no inverter.
    ///
    /// For a simulation that runs a house without a roof through the same
    /// physics as one with. A configuration with no planes has no plant at all.
    pub const DARK: Self = Self {
        ac_nominal: Power::ZERO,
        planes: [Plane::new(Power::ZERO, 0.0, 180.0); MAX_PLANES],
        count: 0,
    };

    /// A plant of `planes` behind an inverter rated `ac_nominal`.
    ///
    /// # Errors
    /// No planes or more than [`MAX_PLANES`], a plane with no rating, a tilt
    /// outside 0–180° or an azimuth outside 0–360°, or an inverter with no
    /// rating.
    pub fn new(ac_nominal: Power, planes: &[Plane]) -> Result<Self, PlantError> {
        if planes.is_empty() || planes.len() > MAX_PLANES {
            return Err(PlantError::Planes(planes.len()));
        }
        let mut plant = Self {
            ac_nominal,
            count: planes.len(),
            ..Self::DARK
        };
        plant.planes[..planes.len()].copy_from_slice(planes);
        plant.inverter()?;
        plant.arrays()?;
        Ok(plant)
    }

    /// A plant with one plane.
    ///
    /// # Errors
    /// As [`PvPlant::new`].
    pub fn single(
        kwp_dc: Power,
        ac_nominal: Power,
        tilt_deg: f64,
        azimuth_deg: f64,
    ) -> Result<Self, PlantError> {
        Self::new(ac_nominal, &[Plane::new(kwp_dc, tilt_deg, azimuth_deg)])
    }

    /// The inverter's AC limit.
    #[must_use]
    pub fn ac_nominal(&self) -> Power {
        self.ac_nominal
    }

    /// The planes, in the order they were given.
    #[must_use]
    pub fn planes(&self) -> &[Plane] {
        self.planes.get(..self.count).unwrap_or_default()
    }

    /// Installed DC power over all planes.
    #[must_use]
    pub fn kwp_dc(&self) -> Power {
        self.planes()
            .iter()
            .fold(Power::ZERO, |sum, plane| sum + plane.kwp_dc)
    }

    /// The plane with the most modules: the one geometry a single-plane
    /// description of the plant keeps.
    #[must_use]
    pub fn main_plane(&self) -> Plane {
        self.planes()
            .iter()
            .copied()
            .reduce(|best, p| if p.kwp_dc > best.kwp_dc { p } else { best })
            .unwrap_or(Self::DARK.planes[0])
    }

    fn inverter(&self) -> Result<pv::Inverter, PlantError> {
        pv::Inverter::pvwatts(self.ac_nominal.get(), INVERTER_NOMINAL_EFFICIENCY)
            .map_err(PlantError::Inverter)
    }

    fn arrays(&self) -> Result<Vec<pv::Array>, PlantError> {
        self.planes()
            .iter()
            .enumerate()
            .map(|(i, plane)| {
                let at = |reason| PlantError::Plane {
                    index: i + 1,
                    reason,
                };
                let surface = Surface::new(plane.tilt_deg, plane.azimuth_deg).map_err(at)?;
                pv::Array::new(surface, plane.kwp_dc.get())
                    .and_then(|a| a.with_albedo(GROUND_ALBEDO))
                    .map_err(at)
            })
            .collect()
    }

    /// AC power for the light over a slot and an air temperature, as a
    /// **negative** value in the load convention. The result is the slot's mean
    /// power, the sunlit share included.
    #[must_use]
    pub fn ac_power(&self, light: Sunlight, ambient_c: f64) -> Power {
        if self.count == 0 || light.ghi.is_nan() || light.ghi <= 0.0 {
            return Power::ZERO;
        }
        // Both were validated when the plant was built.
        let (Ok(arrays), Ok(inverter)) = (self.arrays(), self.inverter()) else {
            return Power::ZERO;
        };
        let weather = Weather::from_ghi(light.ghi, ambient_c, ASSUMED_WIND_M_S)
            .with_stability(light.stability);
        let watts = System::<MAX_PLANES>::from_slice(&arrays, inverter).map_or(0.0, |system| {
            system.ac_power(light.sun, weather, Grade::Forecast)
        });
        if watts.is_finite() && watts > 0.0 {
            -Power::new(watts)
        } else {
            Power::ZERO
        }
    }

    /// Expected production in `slot` under a clear sky, load convention.
    #[must_use]
    pub fn clear_sky_power(&self, at: GeoPoint, slot: Slot, ambient_c: f64) -> Power {
        self.ac_power(Sunlight::under_cloud(at, slot, 0.0), ambient_c)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::{date, datetime};

    const BERLIN: GeoPoint = GeoPoint {
        latitude: 52.52,
        longitude: 13.40,
        altitude_m: 34.0,
    };

    fn slot(t: time::OffsetDateTime) -> Slot {
        Slot::containing(t)
    }

    fn kw(kw: f64) -> Power {
        Power::from_kw(kw)
    }

    fn south(kwp: f64, ac: f64) -> PvPlant {
        PvPlant::single(kw(kwp), kw(ac), 35.0, 180.0).unwrap()
    }

    fn day_kwh(plant: &PvPlant, date: time::Date, ambient_c: f64) -> f64 {
        let start = Slot::containing(ems_core::calendar::day_start_utc(date));
        (0..96)
            .map(|i| {
                plant
                    .clear_sky_power(BERLIN, start.offset(i), ambient_c)
                    .outflow()
                    .kw()
                    * 0.25
            })
            .sum()
    }

    #[test]
    fn at_the_equinox_the_noon_sun_stands_at_ninety_less_the_latitude() {
        // Solar noon in Berlin is about 11:08 UTC; the slot 11:00–11:15 straddles it.
        let sun = sun_position(BERLIN, slot(datetime!(2026-03-20 11:00:00 UTC)));
        assert!(
            (sun.apparent_elevation_deg - (90.0 - BERLIN.latitude)).abs() < 0.5,
            "elevation {}",
            sun.apparent_elevation_deg
        );
        assert!(
            (sun.azimuth_deg - 180.0).abs() < 3.0,
            "azimuth {}",
            sun.azimuth_deg
        );
    }

    #[test]
    fn midsummer_beats_midwinter_by_twice_the_obliquity() {
        let summer = sun_position(BERLIN, slot(datetime!(2026-06-21 11:00:00 UTC)));
        let winter = sun_position(BERLIN, slot(datetime!(2026-12-21 11:00:00 UTC)));
        let spread = summer.elevation_deg - winter.elevation_deg;
        assert!((spread - 46.9).abs() < 0.5, "spread {spread}");
    }

    #[test]
    fn the_slot_mean_carries_the_sunrise() {
        // The first slot of the day with the sun up is lit for part of it only,
        // and its clear sky is the mean over the whole slot.
        let start = Slot::containing(datetime!(2026-06-21 00:00:00 UTC));
        let dawn = (0..48)
            .map(|i| sun_position(BERLIN, start.offset(i)))
            .find(|s| s.is_up())
            .unwrap();
        assert!(
            dawn.sunlit_fraction > 0.0 && dawn.sunlit_fraction < 1.0,
            "{dawn:?}"
        );
        assert!(clear_sky_ghi(dawn) < irradiance::clear_sky_haurwitz(dawn));
    }

    #[test]
    fn the_sun_is_down_at_night_and_the_plant_produces_nothing() {
        let midnight = slot(datetime!(2026-06-21 23:00:00 UTC));
        assert!(!sun_position(BERLIN, midnight).is_up());
        assert_eq!(
            south(9.8, 8.0).clear_sky_power(BERLIN, midnight, 15.0),
            Power::ZERO
        );
    }

    #[test]
    fn an_impossible_location_produces_nothing() {
        let nowhere = GeoPoint {
            latitude: f64::NAN,
            ..BERLIN
        };
        let noon = slot(datetime!(2026-06-21 11:00:00 UTC));
        assert_eq!(
            south(10.0, 10.0).clear_sky_power(nowhere, noon, 20.0),
            Power::ZERO
        );
    }

    #[test]
    fn production_is_negative_in_the_load_convention() {
        let p = south(10.0, 10.0).clear_sky_power(
            BERLIN,
            slot(datetime!(2026-06-21 11:00:00 UTC)),
            20.0,
        );
        assert!(p < Power::ZERO, "got {p}");
    }

    #[test]
    fn a_south_facing_roof_beats_a_north_facing_one() {
        let noon = slot(datetime!(2026-06-21 11:00:00 UTC));
        let north = PvPlant::single(kw(10.0), kw(10.0), 35.0, 0.0).unwrap();
        let s = south(10.0, 10.0)
            .clear_sky_power(BERLIN, noon, 20.0)
            .outflow();
        let n = north.clear_sky_power(BERLIN, noon, 20.0).outflow();
        assert!(s > n * 1.3, "south {s} should clearly beat north {n}");
    }

    #[test]
    fn the_inverter_clips_an_oversized_array() {
        let p = south(20.0, 8.0).clear_sky_power(
            BERLIN,
            slot(datetime!(2026-06-21 11:00:00 UTC)),
            20.0,
        );
        assert_eq!(p, kw(-8.0), "clipped at the inverter's limit");
    }

    #[test]
    fn heat_costs_output() {
        let noon = slot(datetime!(2026-06-21 11:00:00 UTC));
        let plant = south(10.0, 10.0);
        let cool = plant.clear_sky_power(BERLIN, noon, 10.0).outflow();
        let hot = plant.clear_sky_power(BERLIN, noon, 35.0).outflow();
        assert!(
            cool > hot,
            "a cool day should out-produce a hot one: {cool} vs {hot}"
        );
    }

    #[test]
    fn a_summer_day_produces_more_than_a_winter_day() {
        let plant = south(9.8, 8.0);
        let june = day_kwh(&plant, date!(2026 - 06 - 21), 22.0);
        let december = day_kwh(&plant, date!(2026 - 12 - 21), 2.0);
        assert!(
            (40.0..80.0).contains(&june),
            "June clear-sky yield {june} kWh"
        );
        assert!(
            (5.0..25.0).contains(&december),
            "December clear-sky yield {december} kWh"
        );
        assert!(june > december * 2.5);
    }

    #[test]
    fn the_geometry_does_not_move_when_the_clocks_do() {
        // The same UTC either side of the March transition: the model never
        // touches local time.
        let before = sun_position(BERLIN, slot(datetime!(2026-03-28 11:00:00 UTC)));
        let after = sun_position(BERLIN, slot(datetime!(2026-03-30 11:00:00 UTC)));
        assert!((before.elevation_deg - after.elevation_deg).abs() < 1.5);
    }

    #[test]
    fn a_single_plane_plant_is_a_plant_of_one_plane() {
        let one = south(9.8, 8.0);
        let listed = PvPlant::new(kw(8.0), &[Plane::new(kw(9.8), 35.0, 180.0)]).unwrap();
        assert_eq!(one, listed);
        assert_eq!(one.kwp_dc(), kw(9.8));
        assert_eq!(one.main_plane(), Plane::new(kw(9.8), 35.0, 180.0));
    }

    #[test]
    fn a_plant_has_one_to_four_planes_that_make_sense() {
        let p = Plane::new(kw(2.0), 30.0, 180.0);
        assert_eq!(PvPlant::new(kw(8.0), &[]), Err(PlantError::Planes(0)));
        assert_eq!(PvPlant::new(kw(8.0), &[p; 5]), Err(PlantError::Planes(5)));
        assert!(PvPlant::new(kw(8.0), &[p; 4]).is_ok());
        for bad in [
            Plane::new(kw(0.0), 30.0, 180.0),
            Plane::new(kw(2.0), 200.0, 180.0),
            Plane::new(kw(2.0), 30.0, 400.0),
            Plane::new(kw(2.0), f64::NAN, 180.0),
        ] {
            let error = PvPlant::new(kw(8.0), &[p, bad]).unwrap_err();
            assert!(
                matches!(error, PlantError::Plane { index: 2, .. }),
                "{bad:?}: {error}"
            );
        }
        assert!(matches!(
            PvPlant::new(kw(0.0), &[p]),
            Err(PlantError::Inverter(_))
        ));
    }

    /// An east–west roof clips on the inverter's limit for the sum of its
    /// planes, and produces two shoulders where a south roof has one peak.
    #[test]
    fn an_east_west_plant_shares_its_inverter() {
        let east_west = PvPlant::new(
            kw(8.0),
            &[
                Plane::new(kw(6.0), 15.0, 90.0),
                Plane::new(kw(6.0), 15.0, 270.0),
            ],
        )
        .unwrap();
        assert_eq!(east_west.kwp_dc(), kw(12.0));
        let south = south(12.0, 8.0);
        let start = Slot::containing(datetime!(2026-06-21 00:00:00 UTC));
        let mut peak = Power::ZERO;
        for i in 0..96 {
            let p = east_west
                .clear_sky_power(BERLIN, start.offset(i), 20.0)
                .outflow();
            assert!(p <= kw(8.0), "slot {i}: {p} past the inverter");
            peak = peak.max(p);
        }
        assert!(
            peak > kw(7.0),
            "a 12 kWp plant still fills its inverter, peak {peak}"
        );
        let at = |plant: &PvPlant, hh| {
            plant
                .clear_sky_power(
                    BERLIN,
                    slot(datetime!(2026-06-21 00:00:00 UTC) + time::Duration::hours(hh)),
                    20.0,
                )
                .outflow()
        };
        assert!(
            at(&east_west, 5) > at(&south, 5),
            "the east plane wakes first"
        );
        assert!(
            at(&east_west, 17) > at(&south, 17),
            "the west plane works late"
        );
    }

    /// An overcast winter noon is diffuse: tilting the roof towards a sun that
    /// is behind the cloud gains almost nothing.
    #[test]
    fn an_overcast_winter_noon_is_diffuse() {
        let noon = slot(datetime!(2026-12-21 11:00:00 UTC));
        let sun = sun_position(BERLIN, noon);
        let flat = PvPlant::single(kw(10.0), kw(10.0), 0.0, 180.0).unwrap();
        let overcast = clear_sky_ghi(sun) * 0.15;
        let tilted = south(10.0, 10.0)
            .ac_power(Sunlight::new(sun, overcast), 2.0)
            .outflow();
        let level = flat.ac_power(Sunlight::new(sun, overcast), 2.0).outflow();
        assert!(
            tilted < level * 1.15,
            "overcast: tilted {tilted}, flat {level}"
        );
    }

    /// …and a clear one is mostly beam, which the tilt exists for. The gain is
    /// bounded by geometry: no plane gains more on the horizontal than the beam
    /// itself does, `cos θ / cos z`, because the sky and the ground gain less.
    /// In AC the bound has a margin: the tilted plane drives its inverter
    /// harder, where the part-load curve is better, and the flat plane's glass
    /// reflects more of a grazing beam.
    #[test]
    fn a_clear_winter_noon_rewards_the_tilt_up_to_the_beam_ratio() {
        let noon = slot(datetime!(2026-12-21 11:00:00 UTC));
        let sun = sun_position(BERLIN, noon);
        let flat = PvPlant::single(kw(10.0), kw(10.0), 0.0, 180.0).unwrap();
        let ghi = clear_sky_ghi(sun);
        let tilted = south(10.0, 10.0)
            .ac_power(Sunlight::new(sun, ghi), 2.0)
            .outflow();
        let level = flat.ac_power(Sunlight::new(sun, ghi), 2.0).outflow();
        let beam_ratio =
            sun::cos_incidence(sun, Surface::new(35.0, 180.0).unwrap()) / sun.cos_zenith();
        let gain = tilted.get() / level.get();
        assert!(
            gain > 1.5 && gain < beam_ratio * 1.1,
            "clear: gain {gain}, beam ratio {beam_ratio}"
        );
    }

    #[test]
    fn a_trickle_of_light_does_not_become_alternating_current() {
        let noon = slot(datetime!(2026-06-21 11:00:00 UTC));
        let sun = sun_position(BERLIN, noon);
        assert_eq!(
            south(10.0, 10.0).ac_power(Sunlight::new(sun, 0.4), 10.0),
            Power::ZERO
        );
        assert_eq!(
            south(10.0, 10.0).ac_power(Sunlight::new(sun, f64::NAN), 10.0),
            Power::ZERO
        );
    }

    #[test]
    fn a_south_window_sees_more_than_the_ground_in_winter_and_less_in_summer() {
        for (when, gains) in [
            (datetime!(2026-12-21 11:00:00 UTC), true),
            (datetime!(2026-06-21 11:00:00 UTC), false),
        ] {
            let sun = sun_position(BERLIN, slot(when));
            let ghi = clear_sky_ghi(sun);
            let window = Sunlight::new(sun, ghi).on_facade(180.0);
            assert_eq!(window > ghi, gains, "{when}: window {window}, ground {ghi}");
        }
        let night = sun_position(BERLIN, slot(datetime!(2026-12-21 22:00:00 UTC)));
        assert_eq!(Sunlight::new(night, 100.0).on_facade(180.0), 0.0);
        // A façade facing "−90" is a west one.
        let sun = sun_position(BERLIN, slot(datetime!(2026-06-21 15:00:00 UTC)));
        assert_eq!(
            Sunlight::new(sun, 500.0).on_facade(-90.0),
            Sunlight::new(sun, 500.0).on_facade(270.0)
        );
    }

    /// Otherwise a house's rooms and modules disagree about the sun.
    #[test]
    fn a_window_and_a_module_on_the_same_facade_see_the_same_light() {
        let facade =
            PvPlant::single(Power::from_kw(1.0), Power::from_kw(2.0), 90.0, 180.0).unwrap();
        for when in [
            datetime!(2026-01-15 11:00:00 UTC),
            datetime!(2026-04-15 09:00:00 UTC),
            datetime!(2026-06-21 11:00:00 UTC),
        ] {
            for cloud in [0.0, 0.5] {
                let light = Sunlight::under_cloud(BERLIN, slot(when), cloud);
                let window = light.on_facade(180.0);
                let modules = facade.ac_power(light, 25.0).outflow().get();
                // A kilowatt of modules gives a watt per W/m² less its losses,
                // which are about the same whatever the sky.
                let ratio = modules / window;
                assert!((0.70..0.95).contains(&ratio), "{when}, {cloud}: {ratio}");
            }
        }
    }
}
