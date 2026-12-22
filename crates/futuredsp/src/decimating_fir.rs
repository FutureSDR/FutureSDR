//! Decimating FIR Filters
use crate::ComputationStatus;
use crate::Filter;
use crate::Taps;
use core::cmp::Ordering;
use num_complex::Complex;

/// A decimating FIR filter.
///
/// Implementations of this core exist for the following combinations:
/// - `f32` samples, `f32` taps.
/// - `Complex<f32>` samples, `f32` taps.
///
/// Example usage:
/// ```
/// use futuredsp::prelude::*;
/// use futuredsp::DecimatingFirFilter;
///
/// let fir = DecimatingFirFilter::<f32, f32, _>::new(2, [1f32, 2f32, 3f32]);
///
/// let input = [0.0, 1.0, 2.0, 3.0];
/// let mut output = [0.0];
/// fir.filter(&input, &mut output);
/// ```
pub struct DecimatingFirFilter<InputType, OutputType, TA> {
    decimation: usize,
    taps: TA,
    _input_type: core::marker::PhantomData<InputType>,
    _output_type: core::marker::PhantomData<OutputType>,
}

impl<InputType, OutputType, TA> DecimatingFirFilter<InputType, OutputType, TA> {
    /// Create a new non-resampling FIR filter using the given taps.
    pub fn new(decimation: usize, taps: TA) -> Self {
        Self {
            decimation,
            taps,
            _input_type: core::marker::PhantomData,
            _output_type: core::marker::PhantomData,
        }
    }
}

/// Internal helper function to abstract away everything but the core computation.
/// Keep the core out of line so callers share one optimized implementation
/// instead of duplicating the hot loop at arbitrary code alignments.
#[inline(never)]
fn fir_kernel_core<
    InputType,
    OutputType,
    TapsType: Taps,
    MacFn: Fn(OutputType, InputType, TapsType::TapType) -> OutputType,
>(
    taps: &TapsType,
    i: &[InputType],
    o: &mut [OutputType],
    decimation: usize,
    init: OutputType,
    mac: MacFn,
) -> (usize, usize, ComputationStatus)
where
    InputType: Copy,
    OutputType: Copy,
    TapsType::TapType: Copy,
{
    let filterable_samples = (i.len() + 1).saturating_sub(taps.num_taps());
    let consumable = filterable_samples / decimation;

    let (n, status) = match consumable.cmp(&o.len()) {
        Ordering::Greater => (o.len(), ComputationStatus::InsufficientOutput),
        Ordering::Equal => (o.len(), ComputationStatus::BothSufficient),
        Ordering::Less => (consumable, ComputationStatus::InsufficientInput),
    };

    unsafe {
        for k in 0..n {
            let mut sum = init;
            for t in 0..taps.num_taps() {
                sum = mac(
                    sum,
                    *i.get_unchecked(decimation - 1 + k * decimation + t),
                    taps.get(taps.num_taps() - 1 - t),
                );
            }
            *o.get_unchecked_mut(k) = sum;
        }
    }

    (n * decimation, n, status)
}

mod inner {
    use super::*;

    impl<TA: Taps<TapType = f32>> Filter<f32, f32, f32> for DecimatingFirFilter<f32, f32, TA> {
        fn filter(&self, i: &[f32], o: &mut [f32]) -> (usize, usize, ComputationStatus) {
            #[cfg(target_arch = "x86_64")]
            if crate::avx2::has_avx2()
                && self.decimation > 0
                && let Some(taps) = self.taps.as_slice()
                && !taps.is_empty()
            {
                let filterable = (i.len() + 1).saturating_sub(taps.len());
                let consumable = filterable / self.decimation;
                let (n, status) = match consumable.cmp(&o.len()) {
                    Ordering::Greater => (o.len(), ComputationStatus::InsufficientOutput),
                    Ordering::Equal => (o.len(), ComputationStatus::BothSufficient),
                    Ordering::Less => (consumable, ComputationStatus::InsufficientInput),
                };
                if n > 0 {
                    // SAFETY: AVX2 availability and slice length preconditions verified above.
                    unsafe { crate::avx2::decim_real(self.decimation, taps, i, &mut o[..n]) };
                }
                return (n * self.decimation, n, status);
            }
            fir_kernel_core(
                &self.taps,
                i,
                o,
                self.decimation,
                0.0,
                |accum, sample, tap| accum.algebraic_add(sample.algebraic_mul(tap)),
            )
        }
        fn length(&self) -> usize {
            self.taps.num_taps()
        }
    }

    impl<TA: Taps<TapType = f64>> Filter<f64, f64, f64> for DecimatingFirFilter<f64, f64, TA> {
        fn filter(&self, i: &[f64], o: &mut [f64]) -> (usize, usize, ComputationStatus) {
            fir_kernel_core(
                &self.taps,
                i,
                o,
                self.decimation,
                0.0,
                |accum, sample, tap| accum.algebraic_add(sample.algebraic_mul(tap)),
            )
        }
        fn length(&self) -> usize {
            self.taps.num_taps()
        }
    }

    impl<TA: Taps<TapType = f32>> Filter<Complex<f32>, Complex<f32>, f32>
        for DecimatingFirFilter<Complex<f32>, Complex<f32>, TA>
    {
        fn filter(
            &self,
            i: &[Complex<f32>],
            o: &mut [Complex<f32>],
        ) -> (usize, usize, ComputationStatus) {
            #[cfg(target_arch = "x86_64")]
            if crate::avx2::has_avx2()
                && self.decimation > 0
                && let Some(taps) = self.taps.as_slice()
                && !taps.is_empty()
            {
                let filterable = (i.len() + 1).saturating_sub(taps.len());
                let consumable = filterable / self.decimation;
                let (n, status) = match consumable.cmp(&o.len()) {
                    Ordering::Greater => (o.len(), ComputationStatus::InsufficientOutput),
                    Ordering::Equal => (o.len(), ComputationStatus::BothSufficient),
                    Ordering::Less => (consumable, ComputationStatus::InsufficientInput),
                };
                if n > 0 {
                    // SAFETY: AVX2 availability and slice length preconditions verified above.
                    unsafe {
                        crate::avx2::decim_complex_real(self.decimation, taps, i, &mut o[..n]);
                    }
                }
                return (n * self.decimation, n, status);
            }
            fir_kernel_core(
                &self.taps,
                i,
                o,
                self.decimation,
                Complex { re: 0.0, im: 0.0 },
                |accum, sample, tap| Complex {
                    re: accum.re.algebraic_add(sample.re.algebraic_mul(tap)),
                    im: accum.im.algebraic_add(sample.im.algebraic_mul(tap)),
                },
            )
        }
        fn length(&self) -> usize {
            self.taps.num_taps()
        }
    }

    impl<TA: Taps<TapType = f64>> Filter<Complex<f64>, Complex<f64>, f64>
        for DecimatingFirFilter<Complex<f64>, Complex<f64>, TA>
    {
        fn filter(
            &self,
            i: &[Complex<f64>],
            o: &mut [Complex<f64>],
        ) -> (usize, usize, ComputationStatus) {
            fir_kernel_core(
                &self.taps,
                i,
                o,
                self.decimation,
                Complex { re: 0.0, im: 0.0 },
                |accum, sample, tap| Complex {
                    re: accum.re.algebraic_add(sample.re.algebraic_mul(tap)),
                    im: accum.im.algebraic_add(sample.im.algebraic_mul(tap)),
                },
            )
        }
        fn length(&self) -> usize {
            self.taps.num_taps()
        }
    }

    impl<TA: Taps<TapType = Complex<f32>>> Filter<Complex<f32>, Complex<f32>, Complex<f32>>
        for DecimatingFirFilter<Complex<f32>, Complex<f32>, TA>
    {
        fn filter(
            &self,
            i: &[Complex<f32>],
            o: &mut [Complex<f32>],
        ) -> (usize, usize, ComputationStatus) {
            #[cfg(target_arch = "x86_64")]
            if crate::avx2::has_avx2()
                && self.decimation > 0
                && let Some(taps) = self.taps.as_slice()
                && !taps.is_empty()
            {
                let filterable = (i.len() + 1).saturating_sub(taps.len());
                let consumable = filterable / self.decimation;
                let (n, status) = match consumable.cmp(&o.len()) {
                    Ordering::Greater => (o.len(), ComputationStatus::InsufficientOutput),
                    Ordering::Equal => (o.len(), ComputationStatus::BothSufficient),
                    Ordering::Less => (consumable, ComputationStatus::InsufficientInput),
                };
                if n > 0 {
                    // SAFETY: AVX2 availability and slice length preconditions verified above.
                    unsafe {
                        crate::avx2::decim_complex_complex(self.decimation, taps, i, &mut o[..n]);
                    }
                }
                return (n * self.decimation, n, status);
            }
            fir_kernel_core(
                &self.taps,
                i,
                o,
                self.decimation,
                Complex { re: 0.0, im: 0.0 },
                |accum, sample, tap| {
                    let re = sample
                        .re
                        .algebraic_mul(tap.re)
                        .algebraic_sub(sample.im.algebraic_mul(tap.im));
                    let im = sample
                        .re
                        .algebraic_mul(tap.im)
                        .algebraic_add(sample.im.algebraic_mul(tap.re));
                    Complex {
                        re: accum.re.algebraic_add(re),
                        im: accum.im.algebraic_add(im),
                    }
                },
            )
        }
        fn length(&self) -> usize {
            self.taps.num_taps()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decimation_one() {
        let taps: [f32; 3] = [1.0, 2.0, 3.0];
        let fir = DecimatingFirFilter::new(1, taps);
        let input = [1.0, 2.0, 3.0];
        let mut output = [0.0; 3];
        assert_eq!(
            fir.filter(&input, &mut output),
            (1, 1, ComputationStatus::InsufficientInput)
        );
        assert_eq!(output[0], 10.0);

        let mut output = [];
        assert_eq!(
            fir.filter(&input, &mut output),
            (0, 0, ComputationStatus::InsufficientOutput)
        );

        let input = [1.0, 2.0, 3.0, 4.0, 5.0];
        let mut output = [0.0; 2];
        assert_eq!(
            fir.filter(&input, &mut output),
            (2, 2, ComputationStatus::InsufficientOutput)
        );
        assert_eq!(output[0], 10.0);
        assert_eq!(output[1], 16.0);
    }

    #[test]
    fn decimation_two() {
        let taps: [f32; 3] = [1.0, 2.0, 3.0];
        let fir = DecimatingFirFilter::new(2, taps);
        let input = [0.0, 1.0, 2.0, 3.0];
        let mut output = [0.0; 3];
        assert_eq!(
            fir.filter(&input, &mut output),
            (2, 1, ComputationStatus::InsufficientInput)
        );
        assert_eq!(output[0], 10.0);

        let input = [0.0, 1.0, 2.0, 3.0, 4.0];
        let mut output = [0.0; 3];
        assert_eq!(
            fir.filter(&input, &mut output),
            (2, 1, ComputationStatus::InsufficientInput)
        );
        assert_eq!(output[0], 10.0);

        let input = [0.0, 1.0, 2.0, 3.0, 4.0];
        let mut output = [0.0; 1];
        assert_eq!(
            fir.filter(&input, &mut output),
            (2, 1, ComputationStatus::BothSufficient)
        );
        assert_eq!(output[0], 10.0);

        let input = [0.0, 1.0, 2.0, 3.0, 4.0, 5.0];
        let mut output = [0.0; 1];
        assert_eq!(
            fir.filter(&input, &mut output),
            (2, 1, ComputationStatus::InsufficientOutput)
        );
        assert_eq!(output[0], 10.0);

        let input = [0.0, 1.0, 2.0, 3.0, 4.0, 5.0];
        let mut output = [0.0; 3];
        assert_eq!(
            fir.filter(&input, &mut output),
            (4, 2, ComputationStatus::InsufficientInput)
        );
        assert_eq!(output[0], 10.0);
        assert_eq!(output[1], 22.0);

        let mut output = [];
        assert_eq!(
            fir.filter(&input, &mut output),
            (0, 0, ComputationStatus::InsufficientOutput)
        );
    }

    #[test]
    fn decimation_three() {
        let taps: [f32; 3] = [1.0, 2.0, 1.0];
        let fir = DecimatingFirFilter::new(3, taps);
        let input = [0.0, 1.0, 2.0, 3.0];
        let mut output = [0.0; 3];
        assert_eq!(
            fir.filter(&input, &mut output),
            (0, 0, ComputationStatus::InsufficientInput)
        );

        let input = [0.0, 1.0, 2.0, 3.0, 4.0, 5.0];
        let mut output = [0.0; 3];
        assert_eq!(
            fir.filter(&input, &mut output),
            (3, 1, ComputationStatus::InsufficientInput)
        );
        assert_eq!(output[0], 12.0);

        let input = [0.0, 1.0, 2.0, 3.0, 4.0, 5.0];
        let mut output = [0.0; 1];
        assert_eq!(
            fir.filter(&input, &mut output),
            (3, 1, ComputationStatus::BothSufficient)
        );
        assert_eq!(output[0], 12.0);

        let input = [0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0];
        let mut output = [0.0; 3];
        assert_eq!(
            fir.filter(&input, &mut output),
            (3, 1, ComputationStatus::InsufficientInput)
        );
        assert_eq!(output[0], 12.0);

        let input = [0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0];
        let mut output = [0.0; 3];
        assert_eq!(
            fir.filter(&input, &mut output),
            (6, 2, ComputationStatus::InsufficientInput)
        );
        assert_eq!(output[0], 12.0);
        assert_eq!(output[1], 24.0);

        let mut output = [];
        assert_eq!(
            fir.filter(&input, &mut output),
            (0, 0, ComputationStatus::InsufficientOutput)
        );
    }

    /// Tests the "terminating condition" where the input is finished and the
    /// kernel has produced everything it can given the input, and has exactly
    /// filled the output buffer.
    #[test]
    fn terminating_condition() {
        let taps: [f32; 2] = [1.0, 2.0];
        let fir = DecimatingFirFilter::new(1, taps);

        // With 5 input samples and 3 out, we just need more output space
        let input = [1.0, 2.0, 3.0, 4.0, 5.0];
        let mut output = [0.0; 3];
        assert_eq!(
            fir.filter(&input, &mut output),
            (3, 3, ComputationStatus::InsufficientOutput)
        );

        // With 4 input samples and 3 out, we've exactly filled the output
        let input = [1.0, 2.0, 3.0, 4.0];
        let mut output = [0.0; 3];
        assert_eq!(
            fir.filter(&input, &mut output),
            (3, 3, ComputationStatus::BothSufficient)
        );
    }

    #[test]
    fn terminating_condition_f64() {
        let taps: [f64; 2] = [1.0, 2.0];
        let fir = DecimatingFirFilter::new(1, taps);

        // With 5 input samples and 3 out, we just need more output space
        let input = [1.0, 2.0, 3.0, 4.0, 5.0];
        let mut output = [0.0; 3];
        assert_eq!(
            fir.filter(&input, &mut output),
            (3, 3, ComputationStatus::InsufficientOutput)
        );

        // With 4 input samples and 3 out, we've exactly filled the output
        let input = [1.0, 2.0, 3.0, 4.0];
        let mut output = [0.0; 3];
        assert_eq!(
            fir.filter(&input, &mut output),
            (3, 3, ComputationStatus::BothSufficient)
        );
    }
}
