//! Forward-mode numbers. A sound generator written once over `Real` renders
//! plain audio with `f64` and audio plus exact parameter tangents with `Dual<K>`.
//!
//! This is the right tool for recursive filters with a handful of parameters:
//! no tape, no stored state, and the reverse pass through the loss has already
//! reduced the rest of the chain to one number per sample.

use std::ops::{Add, AddAssign, Div, Mul, Neg, Sub, SubAssign};

pub trait Real:
    Copy
    + From<f64>
    + Add<Output = Self>
    + Sub<Output = Self>
    + Mul<Output = Self>
    + Div<Output = Self>
    + Neg<Output = Self>
    + Add<f64, Output = Self>
    + Sub<f64, Output = Self>
    + Mul<f64, Output = Self>
    + AddAssign
    + SubAssign
{
    fn value(self) -> f64;
    /// Apply a scalar function given its value and slope at `self`.
    fn chain(self, value: f64, slope: f64) -> Self;

    fn sin(self) -> Self {
        let (s, c) = self.value().sin_cos();
        self.chain(s, c)
    }
    fn cos(self) -> Self {
        let (s, c) = self.value().sin_cos();
        self.chain(c, -s)
    }
    fn exp(self) -> Self {
        let e = self.value().exp();
        self.chain(e, e)
    }
    fn ln(self) -> Self {
        self.chain(self.value().ln(), 1.0 / self.value())
    }
    fn tanh(self) -> Self {
        let t = self.value().tanh();
        self.chain(t, 1.0 - t * t)
    }
    fn tan(self) -> Self {
        let t = self.value().tan();
        self.chain(t, 1.0 + t * t)
    }
    fn max(self, lo: f64) -> Self {
        if self.value() >= lo { self } else { lo.into() }
    }
    fn min(self, hi: f64) -> Self {
        if self.value() <= hi { self } else { hi.into() }
    }
    fn clamp(self, lo: f64, hi: f64) -> Self {
        self.max(lo).min(hi)
    }
    /// Replace the value but keep the tangent: the gradient of the continuous
    /// quantity stands in for that of its rounded version.
    fn snap(self, value: f64) -> Self {
        self.chain(value, 1.0)
    }
}

impl Real for f64 {
    #[inline]
    fn value(self) -> f64 {
        self
    }
    #[inline]
    fn chain(self, value: f64, _: f64) -> f64 {
        value
    }
}

/// A value and its derivatives with respect to `K` parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Dual<const K: usize> {
    pub v: f64,
    pub d: [f64; K],
}

impl<const K: usize> Dual<K> {
    /// The `k`-th independent variable.
    pub fn variable(v: f64, k: usize) -> Self {
        let mut d = [0.0; K];
        d[k] = 1.0;
        Dual { v, d }
    }

    #[inline]
    fn zip(self, o: Self, v: f64, a: f64, b: f64) -> Self {
        let mut d = self.d;
        for (x, y) in d.iter_mut().zip(&o.d) {
            *x = a * *x + b * y;
        }
        Dual { v, d }
    }
}

impl<const K: usize> Real for Dual<K> {
    #[inline]
    fn value(self) -> f64 {
        self.v
    }
    #[inline]
    fn chain(self, value: f64, slope: f64) -> Self {
        let mut d = self.d;
        d.iter_mut().for_each(|x| *x *= slope);
        Dual { v: value, d }
    }
}

impl<const K: usize> From<f64> for Dual<K> {
    #[inline]
    fn from(v: f64) -> Self {
        Dual { v, d: [0.0; K] }
    }
}

impl<const K: usize> Add for Dual<K> {
    type Output = Self;
    #[inline]
    fn add(self, o: Self) -> Self {
        let mut d = self.d;
        d.iter_mut().zip(&o.d).for_each(|(x, y)| *x += y);
        Dual { v: self.v + o.v, d }
    }
}
impl<const K: usize> Sub for Dual<K> {
    type Output = Self;
    #[inline]
    fn sub(self, o: Self) -> Self {
        let mut d = self.d;
        d.iter_mut().zip(&o.d).for_each(|(x, y)| *x -= y);
        Dual { v: self.v - o.v, d }
    }
}
impl<const K: usize> Mul for Dual<K> {
    type Output = Self;
    #[inline]
    fn mul(self, o: Self) -> Self {
        self.zip(o, self.v * o.v, o.v, self.v)
    }
}
impl<const K: usize> Div for Dual<K> {
    type Output = Self;
    #[inline]
    fn div(self, o: Self) -> Self {
        let r = 1.0 / o.v;
        self.zip(o, self.v * r, r, -self.v * r * r)
    }
}
impl<const K: usize> Neg for Dual<K> {
    type Output = Self;
    #[inline]
    fn neg(self) -> Self {
        self.chain(-self.v, -1.0)
    }
}
impl<const K: usize> Add<f64> for Dual<K> {
    type Output = Self;
    #[inline]
    fn add(self, o: f64) -> Self {
        Dual { v: self.v + o, d: self.d }
    }
}
impl<const K: usize> Sub<f64> for Dual<K> {
    type Output = Self;
    #[inline]
    fn sub(self, o: f64) -> Self {
        Dual { v: self.v - o, d: self.d }
    }
}
impl<const K: usize> Mul<f64> for Dual<K> {
    type Output = Self;
    #[inline]
    fn mul(self, o: f64) -> Self {
        self.chain(self.v * o, o)
    }
}
impl<const K: usize> AddAssign for Dual<K> {
    #[inline]
    fn add_assign(&mut self, o: Self) {
        *self = *self + o;
    }
}
impl<const K: usize> SubAssign for Dual<K> {
    #[inline]
    fn sub_assign(&mut self, o: Self) {
        *self = *self - o;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f<T: Real>(x: T, y: T) -> T {
        ((x * y).sin() / (y + 2.0) + (x * -0.5).exp() * y.tanh() - x.ln() * y.cos()).tan() * 3.0
    }

    #[test]
    fn tangents_match_finite_differences() {
        let (x, y, h) = (0.7, 1.3, 1e-6);
        let d = f(Dual::<2>::variable(x, 0), Dual::variable(y, 1));
        assert!((d.v - f(x, y)).abs() < 1e-14);
        assert!((d.d[0] - (f(x + h, y) - f(x - h, y)) / (2.0 * h)).abs() < 1e-6);
        assert!((d.d[1] - (f(x, y + h) - f(x, y - h)) / (2.0 * h)).abs() < 1e-6);
    }
}
