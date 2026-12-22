//! FIR Filters
use crate::ComputationStatus;
use crate::Filter;
use crate::Taps;
use core::cmp::Ordering;
use num_complex::Complex;

/// A non-resampling FIR filter. Calling `filter()` on this struct always
/// produces exactly as many samples as it consumes.
///
/// Implementations of this core exist for the following combinations:
/// - `f32` samples, `f32` taps.
/// - `Complex<f32>` samples, `f32` taps.
///
/// Example usage:
/// ```
/// use futuredsp::prelude::*;
/// use futuredsp::FirFilter;
///
/// let fir = FirFilter::<f32, f32, _>::new([1f32, 2f32, 3f32]);
///
/// let input = [1.0, 2.0, 3.0];
/// let mut output = [0.0];
/// fir.filter(&input, &mut output);
/// ```
pub struct FirFilter<InputType, OutputType, TA> {
    taps: TA,
    _input_type: core::marker::PhantomData<InputType>,
    _output_type: core::marker::PhantomData<OutputType>,
}

impl<InputType, OutputType, TA> FirFilter<InputType, OutputType, TA> {
    /// Create a new non-resampling FIR filter using the given taps.
    pub fn new(taps: TA) -> Self {
        Self {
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
    const BATCH: usize,
    InputType,
    OutputType,
    TapsType: Taps,
    MacFn: Fn(OutputType, InputType, TapsType::TapType) -> OutputType,
>(
    taps: &TapsType,
    i: &[InputType],
    o: &mut [OutputType],
    init: OutputType,
    mac: MacFn,
) -> (usize, usize, ComputationStatus)
where
    InputType: Copy,
    OutputType: Copy,
    TapsType::TapType: Copy,
{
    let num_taps = taps.num_taps();
    let num_producable_samples = (i.len() + 1).saturating_sub(num_taps);
    let (n, status) = match num_producable_samples.cmp(&o.len()) {
        Ordering::Greater => (o.len(), ComputationStatus::InsufficientOutput),
        Ordering::Equal => (num_producable_samples, ComputationStatus::BothSufficient),
        Ordering::Less => (num_producable_samples, ComputationStatus::InsufficientInput),
    };

    if num_taps == 0 {
        o[..n].fill(init);
        return (n, n, status);
    }

    // Accumulate neighboring outputs together so the compiler can vectorize
    // across outputs and keep their independent sums in registers.
    // Process the remainder below without requiring input or output padding.
    let (batches, tail) = o[..n].as_chunks_mut::<BATCH>();
    for (batch, output) in batches.iter_mut().enumerate() {
        let start = batch * BATCH;
        let input = &i[start..start + BATCH + num_taps - 1];
        let mut sums = [init; BATCH];
        for (t, samples) in input.windows(BATCH).enumerate() {
            let tap = taps.get(num_taps - 1 - t);
            for (sum, &sample) in sums.iter_mut().zip(samples) {
                *sum = mac(*sum, sample, tap);
            }
        }
        *output = sums;
    }

    let start = batches.len() * BATCH;
    for (k, output) in tail.iter_mut().enumerate() {
        let mut sum = init;
        for (t, &sample) in i[start + k..start + k + num_taps].iter().enumerate() {
            sum = mac(sum, sample, taps.get(num_taps - 1 - t));
        }
        *output = sum;
    }

    (n, n, status)
}

mod inner {
    use super::*;

    impl<TA: Taps<TapType = f32>> Filter<f32, f32, f32> for FirFilter<f32, f32, TA> {
        fn filter(&self, i: &[f32], o: &mut [f32]) -> (usize, usize, ComputationStatus) {
            #[cfg(target_arch = "x86_64")]
            if crate::avx2::has_avx2()
                && let Some(taps) = self.taps.as_slice()
                && !taps.is_empty()
            {
                let num_taps = taps.len();
                let num_producable = (i.len() + 1).saturating_sub(num_taps);
                let (n, status) = match num_producable.cmp(&o.len()) {
                    Ordering::Greater => (o.len(), ComputationStatus::InsufficientOutput),
                    Ordering::Equal => (num_producable, ComputationStatus::BothSufficient),
                    Ordering::Less => (num_producable, ComputationStatus::InsufficientInput),
                };
                if n > 0 {
                    // SAFETY: AVX2 availability and slice length preconditions verified above.
                    unsafe { crate::avx2::fir_real(taps, i, &mut o[..n]) };
                }
                return (n, n, status);
            }
            fir_kernel_core::<32, _, _, _, _>(&self.taps, i, o, 0.0, |accum, sample, tap| {
                accum.algebraic_add(sample.algebraic_mul(tap))
            })
        }
        fn length(&self) -> usize {
            self.taps.num_taps()
        }
    }

    impl<TA: Taps<TapType = f64>> Filter<f64, f64, f64> for FirFilter<f64, f64, TA> {
        fn filter(&self, i: &[f64], o: &mut [f64]) -> (usize, usize, ComputationStatus) {
            fir_kernel_core::<32, _, _, _, _>(&self.taps, i, o, 0.0, |accum, sample, tap| {
                accum.algebraic_add(sample.algebraic_mul(tap))
            })
        }
        fn length(&self) -> usize {
            self.taps.num_taps()
        }
    }

    impl<TA: Taps<TapType = f32>> Filter<Complex<f32>, Complex<f32>, f32>
        for FirFilter<Complex<f32>, Complex<f32>, TA>
    {
        fn filter(
            &self,
            i: &[Complex<f32>],
            o: &mut [Complex<f32>],
        ) -> (usize, usize, ComputationStatus) {
            #[cfg(target_arch = "x86_64")]
            if crate::avx2::has_avx2()
                && let Some(taps) = self.taps.as_slice()
                && !taps.is_empty()
            {
                let num_taps = taps.len();
                let num_producable = (i.len() + 1).saturating_sub(num_taps);
                let (n, status) = match num_producable.cmp(&o.len()) {
                    Ordering::Greater => (o.len(), ComputationStatus::InsufficientOutput),
                    Ordering::Equal => (num_producable, ComputationStatus::BothSufficient),
                    Ordering::Less => (num_producable, ComputationStatus::InsufficientInput),
                };
                if n > 0 {
                    // SAFETY: AVX2 availability and slice length preconditions verified above.
                    unsafe { crate::avx2::fir_complex_real(taps, i, &mut o[..n]) };
                }
                return (n, n, status);
            }
            fir_kernel_core::<32, _, _, _, _>(
                &self.taps,
                i,
                o,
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
        for FirFilter<Complex<f64>, Complex<f64>, TA>
    {
        fn filter(
            &self,
            i: &[Complex<f64>],
            o: &mut [Complex<f64>],
        ) -> (usize, usize, ComputationStatus) {
            fir_kernel_core::<32, _, _, _, _>(
                &self.taps,
                i,
                o,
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
        for FirFilter<Complex<f32>, Complex<f32>, TA>
    {
        fn filter(
            &self,
            i: &[Complex<f32>],
            o: &mut [Complex<f32>],
        ) -> (usize, usize, ComputationStatus) {
            #[cfg(target_arch = "x86_64")]
            if crate::avx2::has_avx2()
                && let Some(taps) = self.taps.as_slice()
                && !taps.is_empty()
            {
                let num_taps = taps.len();
                let num_producable = (i.len() + 1).saturating_sub(num_taps);
                let (n, status) = match num_producable.cmp(&o.len()) {
                    Ordering::Greater => (o.len(), ComputationStatus::InsufficientOutput),
                    Ordering::Equal => (num_producable, ComputationStatus::BothSufficient),
                    Ordering::Less => (num_producable, ComputationStatus::InsufficientInput),
                };
                if n > 0 {
                    // SAFETY: AVX2 availability and slice length preconditions verified above.
                    unsafe { crate::avx2::fir_complex_complex(taps, i, &mut o[..n]) };
                }
                return (n, n, status);
            }
            // Complex multiplication needs more intermediate values; use a
            // smaller batch to limit register pressure.
            fir_kernel_core::<16, _, _, _, _>(
                &self.taps,
                i,
                o,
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
    fn direct_fir_kernel() {
        let taps: [f32; 3] = [1.0, 2.0, 3.0];
        let fir = FirFilter::new(taps);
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

        let mut output = [0.0; 3];
        assert_eq!(
            fir.filter(&input, &mut output),
            (1, 1, ComputationStatus::InsufficientInput)
        );
        assert_eq!(output[0], 10.0);

        let input = [1.0, 2.0, 3.0, 4.0, 5.0];
        let mut output = [0.0; 2];
        assert_eq!(
            fir.filter(&input, &mut output),
            (2, 2, ComputationStatus::InsufficientOutput)
        );
        assert_eq!(output[0], 10.0);
        assert_eq!(output[1], 16.0);
    }

    /// Tests the "terminating condition" where the input is finished and the
    /// kernel has produced everything it can given the input, and has exactly
    /// filled the output buffer.
    #[test]
    fn terminating_condition() {
        let taps: [f32; 2] = [1.0, 2.0];
        let fir = FirFilter::new(taps);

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
        let fir = FirFilter::new(taps);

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
