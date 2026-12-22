//! Runtime-dispatched AVX2 kernels for `f32` and `Complex<f32>` FIR,
//! decimating FIR, and polyphase resampling FIR filters.
//!
//! Callers check [`has_avx2`] before invoking any kernel in this module and
//! fall back to the portable scalar implementation otherwise.

use num_complex::Complex;

/// Returns `true` when the current CPU supports AVX2.
#[inline]
pub(crate) fn has_avx2() -> bool {
    std::is_x86_feature_detected!("avx2")
}

#[inline]
fn c32_as_f32_slice(s: &[Complex<f32>]) -> &[f32] {
    // SAFETY: `num_complex::Complex<f32>` is `#[repr(C)]` with two contiguous `f32` fields (`re`, `im`).
    unsafe { core::slice::from_raw_parts(s.as_ptr().cast::<f32>(), s.len() * 2) }
}

#[inline]
fn c32_as_f32_slice_mut(s: &mut [Complex<f32>]) -> &mut [f32] {
    // SAFETY: `num_complex::Complex<f32>` is `#[repr(C)]` with two contiguous `f32` fields (`re`, `im`).
    unsafe { core::slice::from_raw_parts_mut(s.as_mut_ptr().cast::<f32>(), s.len() * 2) }
}

#[inline(always)]
fn reduce4_f32(a0: f32, a1: f32, a2: f32, a3: f32) -> f32 {
    (a0 + a2) + (a1 + a3)
}

#[allow(unsafe_op_in_unsafe_fn)]
mod avx2_impl {
    use super::reduce4_f32;
    use core::arch::x86_64::*;

    #[inline(always)]
    unsafe fn hsum_m128(v: __m128) -> f32 {
        let mut a = [0.0f32; 4];
        _mm_storeu_ps(a.as_mut_ptr(), v);
        reduce4_f32(a[0], a[1], a[2], a[3])
    }

    #[target_feature(enable = "avx2")]
    pub unsafe fn fir_real_avx2(taps: &[f32], inp: &[f32], out: &mut [f32]) {
        let num_taps = taps.len();
        let n = out.len();
        let batch_end = (n / 32) * 32;
        let vzero = _mm256_setzero_ps();
        let mut k = 0usize;

        while k + 16 <= batch_end {
            let mut a0 = vzero;
            let mut a1 = vzero;
            let mut a2 = vzero;
            let mut a3 = vzero;
            let mut b0 = vzero;
            let mut b1 = vzero;
            let mut b2 = vzero;
            let mut b3 = vzero;
            let mut t = 0usize;
            while t + 4 <= num_taps {
                let rev = num_taps - 1 - t;
                let tv0 = _mm256_set1_ps(*taps.get_unchecked(rev));
                let tv1 = _mm256_set1_ps(*taps.get_unchecked(rev - 1));
                let tv2 = _mm256_set1_ps(*taps.get_unchecked(rev - 2));
                let tv3 = _mm256_set1_ps(*taps.get_unchecked(rev - 3));
                let p = inp.as_ptr().add(k + t);
                a0 = _mm256_add_ps(a0, _mm256_mul_ps(_mm256_loadu_ps(p), tv0));
                b0 = _mm256_add_ps(b0, _mm256_mul_ps(_mm256_loadu_ps(p.add(8)), tv0));
                a1 = _mm256_add_ps(a1, _mm256_mul_ps(_mm256_loadu_ps(p.add(1)), tv1));
                b1 = _mm256_add_ps(b1, _mm256_mul_ps(_mm256_loadu_ps(p.add(9)), tv1));
                a2 = _mm256_add_ps(a2, _mm256_mul_ps(_mm256_loadu_ps(p.add(2)), tv2));
                b2 = _mm256_add_ps(b2, _mm256_mul_ps(_mm256_loadu_ps(p.add(10)), tv2));
                a3 = _mm256_add_ps(a3, _mm256_mul_ps(_mm256_loadu_ps(p.add(3)), tv3));
                b3 = _mm256_add_ps(b3, _mm256_mul_ps(_mm256_loadu_ps(p.add(11)), tv3));
                t += 4;
            }
            let mut acc0 = _mm256_add_ps(_mm256_add_ps(a0, a2), _mm256_add_ps(a1, a3));
            let mut acc1 = _mm256_add_ps(_mm256_add_ps(b0, b2), _mm256_add_ps(b1, b3));
            while t < num_taps {
                let tv = _mm256_set1_ps(*taps.get_unchecked(num_taps - 1 - t));
                let p = inp.as_ptr().add(k + t);
                acc0 = _mm256_add_ps(acc0, _mm256_mul_ps(_mm256_loadu_ps(p), tv));
                acc1 = _mm256_add_ps(acc1, _mm256_mul_ps(_mm256_loadu_ps(p.add(8)), tv));
                t += 1;
            }
            _mm256_storeu_ps(out.as_mut_ptr().add(k), acc0);
            _mm256_storeu_ps(out.as_mut_ptr().add(k + 8), acc1);
            k += 16;
        }

        while k < n {
            let mut lo = _mm_setzero_ps();
            let mut hi = _mm_setzero_ps();
            let mut t = 0usize;
            while t + 8 <= num_taps {
                let rev = num_taps - 1 - t;
                let h_lo = _mm_shuffle_ps::<0x1B>(
                    _mm_loadu_ps(taps.as_ptr().add(rev - 3)),
                    _mm_loadu_ps(taps.as_ptr().add(rev - 3)),
                );
                let h_hi = _mm_shuffle_ps::<0x1B>(
                    _mm_loadu_ps(taps.as_ptr().add(rev - 7)),
                    _mm_loadu_ps(taps.as_ptr().add(rev - 7)),
                );
                let p = inp.as_ptr().add(k + t);
                lo = _mm_add_ps(lo, _mm_mul_ps(_mm_loadu_ps(p), h_lo));
                hi = _mm_add_ps(hi, _mm_mul_ps(_mm_loadu_ps(p.add(4)), h_hi));
                t += 8;
            }
            let mut sum = hsum_m128(_mm_add_ps(hi, lo));
            while t < num_taps {
                sum += *inp.get_unchecked(k + t) * *taps.get_unchecked(num_taps - 1 - t);
                t += 1;
            }
            *out.get_unchecked_mut(k) = sum;
            k += 1;
        }
    }

    #[target_feature(enable = "avx2")]
    pub unsafe fn fir_complex_real_avx2(taps: &[f32], inp: &[f32], out: &mut [f32]) {
        let num_taps = taps.len();
        let out_len = out.len();
        let batch_end = (out_len / 64) * 64;
        let vzero = _mm256_setzero_ps();
        let mut o_off = 0usize;

        while o_off + 32 <= batch_end {
            let mut acc0 = vzero;
            let mut acc1 = vzero;
            let mut acc2 = vzero;
            let mut acc3 = vzero;
            let mut t = 0usize;
            while t < num_taps {
                let tv = _mm256_set1_ps(*taps.get_unchecked(num_taps - 1 - t));
                let p = inp.as_ptr().add(o_off + 2 * t);
                acc0 = _mm256_add_ps(acc0, _mm256_mul_ps(_mm256_loadu_ps(p), tv));
                acc1 = _mm256_add_ps(acc1, _mm256_mul_ps(_mm256_loadu_ps(p.add(8)), tv));
                acc2 = _mm256_add_ps(acc2, _mm256_mul_ps(_mm256_loadu_ps(p.add(16)), tv));
                acc3 = _mm256_add_ps(acc3, _mm256_mul_ps(_mm256_loadu_ps(p.add(24)), tv));
                t += 1;
            }
            let dst = out.as_mut_ptr().add(o_off);
            _mm256_storeu_ps(dst, acc0);
            _mm256_storeu_ps(dst.add(8), acc1);
            _mm256_storeu_ps(dst.add(16), acc2);
            _mm256_storeu_ps(dst.add(24), acc3);
            o_off += 32;
        }

        while o_off < out_len {
            let mut sum_re = 0.0f32;
            let mut sum_im = 0.0f32;
            let mut t = 0usize;
            while t < num_taps {
                let tap = *taps.get_unchecked(num_taps - 1 - t);
                let s_idx = o_off + 2 * t;
                sum_re += *inp.get_unchecked(s_idx) * tap;
                sum_im += *inp.get_unchecked(s_idx + 1) * tap;
                t += 1;
            }
            *out.get_unchecked_mut(o_off) = sum_re;
            *out.get_unchecked_mut(o_off + 1) = sum_im;
            o_off += 2;
        }
    }

    #[target_feature(enable = "avx2")]
    pub unsafe fn fir_complex_complex_avx2(taps: &[f32], inp: &[f32], out: &mut [f32]) {
        let num_taps = taps.len() / 2;
        let out_len = out.len();
        let batch_end = (out_len / 32) * 32;
        let vzero = _mm_setzero_ps();
        let mut o_off = 0usize;

        while o_off + 8 <= batch_end {
            let mut ar0 = vzero;
            let mut ai0 = vzero;
            let mut ar1 = vzero;
            let mut ai1 = vzero;
            let mut t = 0usize;
            while t + 2 <= num_taps {
                let rev0 = 2 * (num_taps - 1 - t);
                let rev1 = rev0 - 2;
                let tr0 = _mm_set1_ps(*taps.get_unchecked(rev0));
                let ti0 = _mm_set1_ps(*taps.get_unchecked(rev0 + 1));
                let tr1 = _mm_set1_ps(*taps.get_unchecked(rev1));
                let ti1 = _mm_set1_ps(*taps.get_unchecked(rev1 + 1));

                let p0 = inp.as_ptr().add(o_off + 2 * t);
                let v0 = _mm_loadu_ps(p0);
                let v1 = _mm_loadu_ps(p0.add(4));
                let rx0 = _mm_shuffle_ps::<0x88>(v0, v1);
                let ix0 = _mm_shuffle_ps::<0xDD>(v0, v1);
                ar0 = _mm_sub_ps(_mm_add_ps(ar0, _mm_mul_ps(rx0, tr0)), _mm_mul_ps(ix0, ti0));
                ai0 = _mm_add_ps(ai0, _mm_add_ps(_mm_mul_ps(rx0, ti0), _mm_mul_ps(ix0, tr0)));

                let p1 = p0.add(2);
                let w0 = _mm_loadu_ps(p1);
                let w1 = _mm_loadu_ps(p1.add(4));
                let rx1 = _mm_shuffle_ps::<0x88>(w0, w1);
                let ix1 = _mm_shuffle_ps::<0xDD>(w0, w1);
                ar1 = _mm_sub_ps(_mm_add_ps(ar1, _mm_mul_ps(rx1, tr1)), _mm_mul_ps(ix1, ti1));
                ai1 = _mm_add_ps(ai1, _mm_add_ps(_mm_mul_ps(rx1, ti1), _mm_mul_ps(ix1, tr1)));

                t += 2;
            }
            let mut acc_re = _mm_add_ps(ar0, ar1);
            let mut acc_im = _mm_add_ps(ai0, ai1);
            while t < num_taps {
                let t_idx = 2 * (num_taps - 1 - t);
                let tr = _mm_set1_ps(*taps.get_unchecked(t_idx));
                let ti = _mm_set1_ps(*taps.get_unchecked(t_idx + 1));
                let p = inp.as_ptr().add(o_off + 2 * t);
                let v0 = _mm_loadu_ps(p);
                let v1 = _mm_loadu_ps(p.add(4));
                let rx = _mm_shuffle_ps::<0x88>(v0, v1);
                let ix = _mm_shuffle_ps::<0xDD>(v0, v1);
                acc_re = _mm_sub_ps(_mm_add_ps(acc_re, _mm_mul_ps(rx, tr)), _mm_mul_ps(ix, ti));
                acc_im = _mm_add_ps(acc_im, _mm_add_ps(_mm_mul_ps(rx, ti), _mm_mul_ps(ix, tr)));
                t += 1;
            }
            let out0 = _mm_unpacklo_ps(acc_re, acc_im);
            let out1 = _mm_unpackhi_ps(acc_re, acc_im);
            _mm_storeu_ps(out.as_mut_ptr().add(o_off), out0);
            _mm_storeu_ps(out.as_mut_ptr().add(o_off + 4), out1);
            o_off += 8;
        }

        while o_off < out_len {
            let mut sum_re = 0.0f32;
            let mut sum_im = 0.0f32;
            let mut t = 0usize;
            while t < num_taps {
                let t_idx = 2 * (num_taps - 1 - t);
                let s_idx = o_off + 2 * t;
                let tr = *taps.get_unchecked(t_idx);
                let ti = *taps.get_unchecked(t_idx + 1);
                let sr = *inp.get_unchecked(s_idx);
                let si = *inp.get_unchecked(s_idx + 1);
                sum_re = (sum_re + sr * tr) - si * ti;
                sum_im += sr * ti + si * tr;
                t += 1;
            }
            *out.get_unchecked_mut(o_off) = sum_re;
            *out.get_unchecked_mut(o_off + 1) = sum_im;
            o_off += 2;
        }
    }

    #[target_feature(enable = "avx2")]
    pub unsafe fn decim_real_avx2(decim: usize, taps: &[f32], inp: &[f32], out: &mut [f32]) {
        let num_taps = taps.len();
        let n = out.len();
        let vzero = _mm_setzero_ps();
        let mut k = 0usize;
        let mut base = decim - 1;

        while k + 4 <= n {
            let b0 = base;
            let b1 = base + decim;
            let b2 = b1 + decim;
            let b3 = b2 + decim;
            let mut lo0 = vzero;
            let mut hi0 = vzero;
            let mut lo1 = vzero;
            let mut hi1 = vzero;
            let mut lo2 = vzero;
            let mut hi2 = vzero;
            let mut lo3 = vzero;
            let mut hi3 = vzero;
            let mut t = 0usize;
            while t + 8 <= num_taps {
                let rev = num_taps - 1 - t;
                let h_lo = _mm_shuffle_ps::<0x1B>(
                    _mm_loadu_ps(taps.as_ptr().add(rev - 3)),
                    _mm_loadu_ps(taps.as_ptr().add(rev - 3)),
                );
                let h_hi = _mm_shuffle_ps::<0x1B>(
                    _mm_loadu_ps(taps.as_ptr().add(rev - 7)),
                    _mm_loadu_ps(taps.as_ptr().add(rev - 7)),
                );
                let p0 = inp.as_ptr().add(b0 + t);
                lo0 = _mm_add_ps(lo0, _mm_mul_ps(_mm_loadu_ps(p0), h_lo));
                hi0 = _mm_add_ps(hi0, _mm_mul_ps(_mm_loadu_ps(p0.add(4)), h_hi));

                let p1 = inp.as_ptr().add(b1 + t);
                lo1 = _mm_add_ps(lo1, _mm_mul_ps(_mm_loadu_ps(p1), h_lo));
                hi1 = _mm_add_ps(hi1, _mm_mul_ps(_mm_loadu_ps(p1.add(4)), h_hi));

                let p2 = inp.as_ptr().add(b2 + t);
                lo2 = _mm_add_ps(lo2, _mm_mul_ps(_mm_loadu_ps(p2), h_lo));
                hi2 = _mm_add_ps(hi2, _mm_mul_ps(_mm_loadu_ps(p2.add(4)), h_hi));

                let p3 = inp.as_ptr().add(b3 + t);
                lo3 = _mm_add_ps(lo3, _mm_mul_ps(_mm_loadu_ps(p3), h_lo));
                hi3 = _mm_add_ps(hi3, _mm_mul_ps(_mm_loadu_ps(p3.add(4)), h_hi));
                t += 8;
            }
            let mut s0 = hsum_m128(_mm_add_ps(hi0, lo0));
            let mut s1 = hsum_m128(_mm_add_ps(hi1, lo1));
            let mut s2 = hsum_m128(_mm_add_ps(hi2, lo2));
            let mut s3 = hsum_m128(_mm_add_ps(hi3, lo3));
            while t < num_taps {
                let tap = *taps.get_unchecked(num_taps - 1 - t);
                s0 += *inp.get_unchecked(b0 + t) * tap;
                s1 += *inp.get_unchecked(b1 + t) * tap;
                s2 += *inp.get_unchecked(b2 + t) * tap;
                s3 += *inp.get_unchecked(b3 + t) * tap;
                t += 1;
            }
            *out.get_unchecked_mut(k) = s0;
            *out.get_unchecked_mut(k + 1) = s1;
            *out.get_unchecked_mut(k + 2) = s2;
            *out.get_unchecked_mut(k + 3) = s3;
            k += 4;
            base += 4 * decim;
        }

        while k < n {
            let mut lo = vzero;
            let mut hi = vzero;
            let mut t = 0usize;
            while t + 8 <= num_taps {
                let rev = num_taps - 1 - t;
                let h_lo = _mm_shuffle_ps::<0x1B>(
                    _mm_loadu_ps(taps.as_ptr().add(rev - 3)),
                    _mm_loadu_ps(taps.as_ptr().add(rev - 3)),
                );
                let h_hi = _mm_shuffle_ps::<0x1B>(
                    _mm_loadu_ps(taps.as_ptr().add(rev - 7)),
                    _mm_loadu_ps(taps.as_ptr().add(rev - 7)),
                );
                let p = inp.as_ptr().add(base + t);
                lo = _mm_add_ps(lo, _mm_mul_ps(_mm_loadu_ps(p), h_lo));
                hi = _mm_add_ps(hi, _mm_mul_ps(_mm_loadu_ps(p.add(4)), h_hi));
                t += 8;
            }
            let mut sum = hsum_m128(_mm_add_ps(hi, lo));
            while t < num_taps {
                sum += *inp.get_unchecked(base + t) * *taps.get_unchecked(num_taps - 1 - t);
                t += 1;
            }
            *out.get_unchecked_mut(k) = sum;
            k += 1;
            base += decim;
        }
    }

    #[target_feature(enable = "avx2")]
    pub unsafe fn decim_complex_real_avx2(
        decim: usize,
        taps: &[f32],
        inp: &[f32],
        out: &mut [f32],
    ) {
        let num_taps = taps.len();
        let n = out.len() / 2;
        let vzero8 = _mm256_setzero_ps();
        let mut k = 0usize;
        let mut base = decim - 1;

        while k + 4 <= n {
            let b0 = base;
            let b1 = base + decim;
            let b2 = b1 + decim;
            let b3 = b2 + decim;
            let mut lo0 = vzero8;
            let mut hi0 = vzero8;
            let mut lo1 = vzero8;
            let mut hi1 = vzero8;
            let mut lo2 = vzero8;
            let mut hi2 = vzero8;
            let mut lo3 = vzero8;
            let mut hi3 = vzero8;
            let mut t = 0usize;
            while t + 8 <= num_taps {
                let rev = num_taps - 1 - t;
                let h_lo = _mm256_setr_ps(
                    *taps.get_unchecked(rev),
                    *taps.get_unchecked(rev),
                    *taps.get_unchecked(rev - 1),
                    *taps.get_unchecked(rev - 1),
                    *taps.get_unchecked(rev - 2),
                    *taps.get_unchecked(rev - 2),
                    *taps.get_unchecked(rev - 3),
                    *taps.get_unchecked(rev - 3),
                );
                let h_hi = _mm256_setr_ps(
                    *taps.get_unchecked(rev - 4),
                    *taps.get_unchecked(rev - 4),
                    *taps.get_unchecked(rev - 5),
                    *taps.get_unchecked(rev - 5),
                    *taps.get_unchecked(rev - 6),
                    *taps.get_unchecked(rev - 6),
                    *taps.get_unchecked(rev - 7),
                    *taps.get_unchecked(rev - 7),
                );
                let p0 = inp.as_ptr().add(2 * (b0 + t));
                lo0 = _mm256_add_ps(lo0, _mm256_mul_ps(_mm256_loadu_ps(p0), h_lo));
                hi0 = _mm256_add_ps(hi0, _mm256_mul_ps(_mm256_loadu_ps(p0.add(8)), h_hi));

                let p1 = inp.as_ptr().add(2 * (b1 + t));
                lo1 = _mm256_add_ps(lo1, _mm256_mul_ps(_mm256_loadu_ps(p1), h_lo));
                hi1 = _mm256_add_ps(hi1, _mm256_mul_ps(_mm256_loadu_ps(p1.add(8)), h_hi));

                let p2 = inp.as_ptr().add(2 * (b2 + t));
                lo2 = _mm256_add_ps(lo2, _mm256_mul_ps(_mm256_loadu_ps(p2), h_lo));
                hi2 = _mm256_add_ps(hi2, _mm256_mul_ps(_mm256_loadu_ps(p2.add(8)), h_hi));

                let p3 = inp.as_ptr().add(2 * (b3 + t));
                lo3 = _mm256_add_ps(lo3, _mm256_mul_ps(_mm256_loadu_ps(p3), h_lo));
                hi3 = _mm256_add_ps(hi3, _mm256_mul_ps(_mm256_loadu_ps(p3.add(8)), h_hi));
                t += 8;
            }
            let mut s0 = [0.0f32; 8];
            let mut s1 = [0.0f32; 8];
            let mut s2 = [0.0f32; 8];
            let mut s3 = [0.0f32; 8];
            _mm256_storeu_ps(s0.as_mut_ptr(), _mm256_add_ps(hi0, lo0));
            _mm256_storeu_ps(s1.as_mut_ptr(), _mm256_add_ps(hi1, lo1));
            _mm256_storeu_ps(s2.as_mut_ptr(), _mm256_add_ps(hi2, lo2));
            _mm256_storeu_ps(s3.as_mut_ptr(), _mm256_add_ps(hi3, lo3));
            let mut sr0 = reduce4_f32(s0[0], s0[2], s0[4], s0[6]);
            let mut si0 = reduce4_f32(s0[1], s0[3], s0[5], s0[7]);
            let mut sr1 = reduce4_f32(s1[0], s1[2], s1[4], s1[6]);
            let mut si1 = reduce4_f32(s1[1], s1[3], s1[5], s1[7]);
            let mut sr2 = reduce4_f32(s2[0], s2[2], s2[4], s2[6]);
            let mut si2 = reduce4_f32(s2[1], s2[3], s2[5], s2[7]);
            let mut sr3 = reduce4_f32(s3[0], s3[2], s3[4], s3[6]);
            let mut si3 = reduce4_f32(s3[1], s3[3], s3[5], s3[7]);
            while t < num_taps {
                let tap = *taps.get_unchecked(num_taps - 1 - t);
                let p0 = 2 * (b0 + t);
                let p1 = 2 * (b1 + t);
                let p2 = 2 * (b2 + t);
                let p3 = 2 * (b3 + t);
                sr0 += *inp.get_unchecked(p0) * tap;
                si0 += *inp.get_unchecked(p0 + 1) * tap;
                sr1 += *inp.get_unchecked(p1) * tap;
                si1 += *inp.get_unchecked(p1 + 1) * tap;
                sr2 += *inp.get_unchecked(p2) * tap;
                si2 += *inp.get_unchecked(p2 + 1) * tap;
                sr3 += *inp.get_unchecked(p3) * tap;
                si3 += *inp.get_unchecked(p3 + 1) * tap;
                t += 1;
            }
            let o = 2 * k;
            *out.get_unchecked_mut(o) = sr0;
            *out.get_unchecked_mut(o + 1) = si0;
            *out.get_unchecked_mut(o + 2) = sr1;
            *out.get_unchecked_mut(o + 3) = si1;
            *out.get_unchecked_mut(o + 4) = sr2;
            *out.get_unchecked_mut(o + 5) = si2;
            *out.get_unchecked_mut(o + 6) = sr3;
            *out.get_unchecked_mut(o + 7) = si3;
            k += 4;
            base += 4 * decim;
        }

        while k < n {
            let mut lo = vzero8;
            let mut hi = vzero8;
            let mut t = 0usize;
            while t + 8 <= num_taps {
                let rev = num_taps - 1 - t;
                let h_lo = _mm256_setr_ps(
                    *taps.get_unchecked(rev),
                    *taps.get_unchecked(rev),
                    *taps.get_unchecked(rev - 1),
                    *taps.get_unchecked(rev - 1),
                    *taps.get_unchecked(rev - 2),
                    *taps.get_unchecked(rev - 2),
                    *taps.get_unchecked(rev - 3),
                    *taps.get_unchecked(rev - 3),
                );
                let h_hi = _mm256_setr_ps(
                    *taps.get_unchecked(rev - 4),
                    *taps.get_unchecked(rev - 4),
                    *taps.get_unchecked(rev - 5),
                    *taps.get_unchecked(rev - 5),
                    *taps.get_unchecked(rev - 6),
                    *taps.get_unchecked(rev - 6),
                    *taps.get_unchecked(rev - 7),
                    *taps.get_unchecked(rev - 7),
                );
                let p = inp.as_ptr().add(2 * (base + t));
                lo = _mm256_add_ps(lo, _mm256_mul_ps(_mm256_loadu_ps(p), h_lo));
                hi = _mm256_add_ps(hi, _mm256_mul_ps(_mm256_loadu_ps(p.add(8)), h_hi));
                t += 8;
            }
            let mut s = [0.0f32; 8];
            _mm256_storeu_ps(s.as_mut_ptr(), _mm256_add_ps(hi, lo));
            let mut sum_re = reduce4_f32(s[0], s[2], s[4], s[6]);
            let mut sum_im = reduce4_f32(s[1], s[3], s[5], s[7]);
            while t < num_taps {
                let tap = *taps.get_unchecked(num_taps - 1 - t);
                let p = 2 * (base + t);
                sum_re += *inp.get_unchecked(p) * tap;
                sum_im += *inp.get_unchecked(p + 1) * tap;
                t += 1;
            }
            *out.get_unchecked_mut(2 * k) = sum_re;
            *out.get_unchecked_mut(2 * k + 1) = sum_im;
            k += 1;
            base += decim;
        }
    }

    #[target_feature(enable = "avx2")]
    pub unsafe fn decim_complex_complex_avx2(
        decim: usize,
        taps: &[f32],
        inp: &[f32],
        out: &mut [f32],
    ) {
        let num_taps = taps.len() / 2;
        let n = out.len() / 2;
        let vzero = _mm_setzero_ps();
        let mut k = 0usize;
        let mut base = decim - 1;

        while k + 4 <= n {
            let s1 = 2 * decim;
            let s2 = s1 + s1;
            let s3 = s2 + s1;
            let mut acc_re = vzero;
            let mut acc_im = vzero;
            let mut t = 0usize;
            while t < num_taps {
                let t_idx = 2 * (num_taps - 1 - t);
                let tr = _mm_set1_ps(*taps.get_unchecked(t_idx));
                let ti = _mm_set1_ps(*taps.get_unchecked(t_idx + 1));
                let p = 2 * (base + t);
                let rx = _mm_setr_ps(
                    *inp.get_unchecked(p),
                    *inp.get_unchecked(p + s1),
                    *inp.get_unchecked(p + s2),
                    *inp.get_unchecked(p + s3),
                );
                let ix = _mm_setr_ps(
                    *inp.get_unchecked(p + 1),
                    *inp.get_unchecked(p + s1 + 1),
                    *inp.get_unchecked(p + s2 + 1),
                    *inp.get_unchecked(p + s3 + 1),
                );
                acc_re = _mm_sub_ps(_mm_add_ps(acc_re, _mm_mul_ps(rx, tr)), _mm_mul_ps(ix, ti));
                acc_im = _mm_add_ps(acc_im, _mm_add_ps(_mm_mul_ps(rx, ti), _mm_mul_ps(ix, tr)));
                t += 1;
            }
            let out0 = _mm_unpacklo_ps(acc_re, acc_im);
            let out1 = _mm_unpackhi_ps(acc_re, acc_im);
            _mm_storeu_ps(out.as_mut_ptr().add(2 * k), out0);
            _mm_storeu_ps(out.as_mut_ptr().add(2 * k + 4), out1);
            k += 4;
            base += 4 * decim;
        }

        while k < n {
            let mut sum_re = 0.0f32;
            let mut sum_im = 0.0f32;
            let mut t = 0usize;
            while t < num_taps {
                let t_idx = 2 * (num_taps - 1 - t);
                let s_idx = 2 * (base + t);
                let tr = *taps.get_unchecked(t_idx);
                let ti = *taps.get_unchecked(t_idx + 1);
                let sr = *inp.get_unchecked(s_idx);
                let si = *inp.get_unchecked(s_idx + 1);
                sum_re = (sum_re + sr * tr) - si * ti;
                sum_im += sr * ti + si * tr;
                t += 1;
            }
            *out.get_unchecked_mut(2 * k) = sum_re;
            *out.get_unchecked_mut(2 * k + 1) = sum_im;
            k += 1;
            base += decim;
        }
    }

    #[target_feature(enable = "avx2")]
    pub unsafe fn resamp_real_avx2(
        interp: usize,
        decim: usize,
        taps: &[f32],
        inp: &[f32],
        out: &mut [f32],
    ) {
        let num_taps = taps.len() / interp;
        let n_blocks = out.len() / interp;
        let vzero = _mm256_setzero_ps();
        let mut blk = 0usize;

        while blk + 8 <= n_blocks {
            let mut p = 0usize;
            while p < interp {
                let pd = p * decim;
                let bank_idx = pd % interp;
                let in_base = blk * decim + pd / interp;
                let mut acc = vzero;
                if decim == 2 {
                    let mut t = 0usize;
                    while t + 2 <= num_taps {
                        let ptr = inp.as_ptr().add(in_base + t);
                        let v0 = _mm256_loadu_ps(ptr);
                        let v1 = _mm256_loadu_ps(ptr.add(8));
                        // Deinterleave 16 floats into 8 even (x0) and 8 odd (x1).
                        let e_lo = _mm256_shuffle_ps::<0x88>(v0, v1);
                        let o_lo = _mm256_shuffle_ps::<0xDD>(v0, v1);
                        let x0 =
                            _mm256_castpd_ps(_mm256_permute4x64_pd::<0xD8>(_mm256_castps_pd(e_lo)));
                        let x1 =
                            _mm256_castpd_ps(_mm256_permute4x64_pd::<0xD8>(_mm256_castps_pd(o_lo)));
                        let rev = num_taps - 1 - t;
                        let t0 = _mm256_set1_ps(*taps.get_unchecked(interp * rev + bank_idx));
                        let t1 = _mm256_set1_ps(*taps.get_unchecked(interp * (rev - 1) + bank_idx));
                        acc = _mm256_add_ps(acc, _mm256_mul_ps(x0, t0));
                        acc = _mm256_add_ps(acc, _mm256_mul_ps(x1, t1));
                        t += 2;
                    }
                    while t < num_taps {
                        let s = in_base + t;
                        let xv = _mm256_setr_ps(
                            *inp.get_unchecked(s),
                            *inp.get_unchecked(s + 2),
                            *inp.get_unchecked(s + 4),
                            *inp.get_unchecked(s + 6),
                            *inp.get_unchecked(s + 8),
                            *inp.get_unchecked(s + 10),
                            *inp.get_unchecked(s + 12),
                            *inp.get_unchecked(s + 14),
                        );
                        let tv = _mm256_set1_ps(
                            *taps.get_unchecked(interp * (num_taps - 1 - t) + bank_idx),
                        );
                        acc = _mm256_add_ps(acc, _mm256_mul_ps(xv, tv));
                        t += 1;
                    }
                } else {
                    let d2 = decim + decim;
                    let d3 = d2 + decim;
                    let d4 = d2 + d2;
                    let d5 = d4 + decim;
                    let d6 = d4 + d2;
                    let d7 = d4 + d3;
                    let mut t = 0usize;
                    while t < num_taps {
                        let s = in_base + t;
                        let xv = _mm256_setr_ps(
                            *inp.get_unchecked(s),
                            *inp.get_unchecked(s + decim),
                            *inp.get_unchecked(s + d2),
                            *inp.get_unchecked(s + d3),
                            *inp.get_unchecked(s + d4),
                            *inp.get_unchecked(s + d5),
                            *inp.get_unchecked(s + d6),
                            *inp.get_unchecked(s + d7),
                        );
                        let tv = _mm256_set1_ps(
                            *taps.get_unchecked(interp * (num_taps - 1 - t) + bank_idx),
                        );
                        acc = _mm256_add_ps(acc, _mm256_mul_ps(xv, tv));
                        t += 1;
                    }
                }
                let mut vals = [0.0f32; 8];
                _mm256_storeu_ps(vals.as_mut_ptr(), acc);
                let ob = blk * interp + p;
                *out.get_unchecked_mut(ob) = vals[0];
                *out.get_unchecked_mut(ob + interp) = vals[1];
                *out.get_unchecked_mut(ob + 2 * interp) = vals[2];
                *out.get_unchecked_mut(ob + 3 * interp) = vals[3];
                *out.get_unchecked_mut(ob + 4 * interp) = vals[4];
                *out.get_unchecked_mut(ob + 5 * interp) = vals[5];
                *out.get_unchecked_mut(ob + 6 * interp) = vals[6];
                *out.get_unchecked_mut(ob + 7 * interp) = vals[7];
                p += 1;
            }
            blk += 8;
        }

        while blk < n_blocks {
            let mut p = 0usize;
            while p < interp {
                let pd = p * decim;
                let bank_idx = pd % interp;
                let in_base = blk * decim + pd / interp;
                let mut sum = 0.0f32;
                let mut t = 0usize;
                while t < num_taps {
                    let tap_idx = interp * (num_taps - 1 - t) + bank_idx;
                    sum += *inp.get_unchecked(in_base + t) * *taps.get_unchecked(tap_idx);
                    t += 1;
                }
                *out.get_unchecked_mut(blk * interp + p) = sum;
                p += 1;
            }
            blk += 1;
        }
    }

    #[target_feature(enable = "avx2")]
    pub unsafe fn resamp_complex_real_avx2(
        interp: usize,
        decim: usize,
        taps: &[f32],
        inp: &[f32],
        out: &mut [f32],
    ) {
        let num_taps = taps.len() / interp;
        let n_blocks = (out.len() / 2) / interp;
        let vzero = _mm_setzero_ps();
        let mut blk = 0usize;

        while blk + 4 <= n_blocks {
            let mut p = 0usize;
            while p < interp {
                let pd = p * decim;
                let bank_idx = pd % interp;
                let in_base = blk * decim + pd / interp;
                let mut acc_re = vzero;
                let mut acc_im = vzero;
                if decim == 2 {
                    let mut t = 0usize;
                    while t + 2 <= num_taps {
                        let ptr = inp.as_ptr().add(2 * (in_base + t));
                        let a0 = _mm_loadu_ps(ptr);
                        let a1 = _mm_loadu_ps(ptr.add(4));
                        let b0 = _mm_loadu_ps(ptr.add(8));
                        let b1 = _mm_loadu_ps(ptr.add(12));
                        let r0 = _mm_shuffle_ps::<0x88>(a0, a1);
                        let i0 = _mm_shuffle_ps::<0xDD>(a0, a1);
                        let r1 = _mm_shuffle_ps::<0x88>(b0, b1);
                        let i1 = _mm_shuffle_ps::<0xDD>(b0, b1);
                        let rx0 = _mm_shuffle_ps::<0x88>(r0, r1);
                        let rx1 = _mm_shuffle_ps::<0xDD>(r0, r1);
                        let ix0 = _mm_shuffle_ps::<0x88>(i0, i1);
                        let ix1 = _mm_shuffle_ps::<0xDD>(i0, i1);
                        let rev = num_taps - 1 - t;
                        let tv0 = _mm_set1_ps(*taps.get_unchecked(interp * rev + bank_idx));
                        let tv1 = _mm_set1_ps(*taps.get_unchecked(interp * (rev - 1) + bank_idx));
                        acc_re = _mm_add_ps(acc_re, _mm_mul_ps(rx0, tv0));
                        acc_im = _mm_add_ps(acc_im, _mm_mul_ps(ix0, tv0));
                        acc_re = _mm_add_ps(acc_re, _mm_mul_ps(rx1, tv1));
                        acc_im = _mm_add_ps(acc_im, _mm_mul_ps(ix1, tv1));
                        t += 2;
                    }
                    while t < num_taps {
                        let s = 2 * (in_base + t);
                        let rx = _mm_setr_ps(
                            *inp.get_unchecked(s),
                            *inp.get_unchecked(s + 4),
                            *inp.get_unchecked(s + 8),
                            *inp.get_unchecked(s + 12),
                        );
                        let ix = _mm_setr_ps(
                            *inp.get_unchecked(s + 1),
                            *inp.get_unchecked(s + 5),
                            *inp.get_unchecked(s + 9),
                            *inp.get_unchecked(s + 13),
                        );
                        let tv = _mm_set1_ps(
                            *taps.get_unchecked(interp * (num_taps - 1 - t) + bank_idx),
                        );
                        acc_re = _mm_add_ps(acc_re, _mm_mul_ps(rx, tv));
                        acc_im = _mm_add_ps(acc_im, _mm_mul_ps(ix, tv));
                        t += 1;
                    }
                } else {
                    let s1 = 2 * decim;
                    let s2 = s1 + s1;
                    let s3 = s2 + s1;
                    let mut t = 0usize;
                    while t < num_taps {
                        let s = 2 * (in_base + t);
                        let rx = _mm_setr_ps(
                            *inp.get_unchecked(s),
                            *inp.get_unchecked(s + s1),
                            *inp.get_unchecked(s + s2),
                            *inp.get_unchecked(s + s3),
                        );
                        let ix = _mm_setr_ps(
                            *inp.get_unchecked(s + 1),
                            *inp.get_unchecked(s + s1 + 1),
                            *inp.get_unchecked(s + s2 + 1),
                            *inp.get_unchecked(s + s3 + 1),
                        );
                        let tv = _mm_set1_ps(
                            *taps.get_unchecked(interp * (num_taps - 1 - t) + bank_idx),
                        );
                        acc_re = _mm_add_ps(acc_re, _mm_mul_ps(rx, tv));
                        acc_im = _mm_add_ps(acc_im, _mm_mul_ps(ix, tv));
                        t += 1;
                    }
                }
                let mut vr = [0.0f32; 4];
                let mut vi = [0.0f32; 4];
                _mm_storeu_ps(vr.as_mut_ptr(), acc_re);
                _mm_storeu_ps(vi.as_mut_ptr(), acc_im);
                let ob = blk * interp + p;
                for j in 0..4 {
                    let idx = 2 * (ob + j * interp);
                    *out.get_unchecked_mut(idx) = vr[j];
                    *out.get_unchecked_mut(idx + 1) = vi[j];
                }
                p += 1;
            }
            blk += 4;
        }

        while blk < n_blocks {
            let mut p = 0usize;
            while p < interp {
                let pd = p * decim;
                let bank_idx = pd % interp;
                let in_base = blk * decim + pd / interp;
                let mut sum_re = 0.0f32;
                let mut sum_im = 0.0f32;
                let mut t = 0usize;
                while t < num_taps {
                    let tap = *taps.get_unchecked(interp * (num_taps - 1 - t) + bank_idx);
                    let s = 2 * (in_base + t);
                    sum_re += *inp.get_unchecked(s) * tap;
                    sum_im += *inp.get_unchecked(s + 1) * tap;
                    t += 1;
                }
                let idx = 2 * (blk * interp + p);
                *out.get_unchecked_mut(idx) = sum_re;
                *out.get_unchecked_mut(idx + 1) = sum_im;
                p += 1;
            }
            blk += 1;
        }
    }
}

#[inline]
pub(crate) unsafe fn fir_real(taps: &[f32], inp: &[f32], out: &mut [f32]) {
    debug_assert!(has_avx2());
    // SAFETY: Caller verified AVX2 availability and slice length preconditions.
    unsafe {
        avx2_impl::fir_real_avx2(taps, inp, out);
    }
}

#[inline]
pub(crate) unsafe fn fir_complex_real(
    taps: &[f32],
    inp: &[Complex<f32>],
    out: &mut [Complex<f32>],
) {
    debug_assert!(has_avx2());
    // SAFETY: Caller verified AVX2 availability and slice length preconditions.
    unsafe {
        avx2_impl::fir_complex_real_avx2(taps, c32_as_f32_slice(inp), c32_as_f32_slice_mut(out));
    }
}

#[inline]
pub(crate) unsafe fn fir_complex_complex(
    taps: &[Complex<f32>],
    inp: &[Complex<f32>],
    out: &mut [Complex<f32>],
) {
    debug_assert!(has_avx2());
    // SAFETY: Caller verified AVX2 availability and slice length preconditions.
    unsafe {
        avx2_impl::fir_complex_complex_avx2(
            c32_as_f32_slice(taps),
            c32_as_f32_slice(inp),
            c32_as_f32_slice_mut(out),
        );
    }
}

#[inline]
pub(crate) unsafe fn decim_real(decim: usize, taps: &[f32], inp: &[f32], out: &mut [f32]) {
    debug_assert!(has_avx2());
    // SAFETY: Caller verified AVX2 availability and slice length preconditions.
    unsafe {
        avx2_impl::decim_real_avx2(decim, taps, inp, out);
    }
}

#[inline]
pub(crate) unsafe fn decim_complex_real(
    decim: usize,
    taps: &[f32],
    inp: &[Complex<f32>],
    out: &mut [Complex<f32>],
) {
    debug_assert!(has_avx2());
    // SAFETY: Caller verified AVX2 availability and slice length preconditions.
    unsafe {
        avx2_impl::decim_complex_real_avx2(
            decim,
            taps,
            c32_as_f32_slice(inp),
            c32_as_f32_slice_mut(out),
        );
    }
}

#[inline]
pub(crate) unsafe fn decim_complex_complex(
    decim: usize,
    taps: &[Complex<f32>],
    inp: &[Complex<f32>],
    out: &mut [Complex<f32>],
) {
    debug_assert!(has_avx2());
    // SAFETY: Caller verified AVX2 availability and slice length preconditions.
    unsafe {
        avx2_impl::decim_complex_complex_avx2(
            decim,
            c32_as_f32_slice(taps),
            c32_as_f32_slice(inp),
            c32_as_f32_slice_mut(out),
        );
    }
}

#[inline]
pub(crate) unsafe fn resamp_real(
    interp: usize,
    decim: usize,
    taps: &[f32],
    inp: &[f32],
    out: &mut [f32],
) {
    debug_assert!(has_avx2());
    // SAFETY: Caller verified AVX2 availability and slice length preconditions.
    unsafe {
        avx2_impl::resamp_real_avx2(interp, decim, taps, inp, out);
    }
}

#[inline]
pub(crate) unsafe fn resamp_complex_real(
    interp: usize,
    decim: usize,
    taps: &[f32],
    inp: &[Complex<f32>],
    out: &mut [Complex<f32>],
) {
    debug_assert!(has_avx2());
    // SAFETY: Caller verified AVX2 availability and slice length preconditions.
    unsafe {
        avx2_impl::resamp_complex_real_avx2(
            interp,
            decim,
            taps,
            c32_as_f32_slice(inp),
            c32_as_f32_slice_mut(out),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DecimatingFirFilter;
    use crate::Filter;
    use crate::FirFilter;
    use crate::PolyphaseResamplingFir;
    use crate::Taps;
    use alloc::vec::Vec;

    /// Non-contiguous `Taps` wrapper that forces the portable scalar fallback
    /// (`as_slice()` returns `None`) so AVX2 and scalar paths can be compared directly.
    struct ScalarOnlyTaps<T>(Vec<T>);

    impl<T: Send + Sync + Copy> Taps for ScalarOnlyTaps<T> {
        type TapType = T;

        fn num_taps(&self) -> usize {
            self.0.len()
        }

        fn get(&self, index: usize) -> T {
            self.0[index]
        }
    }

    fn assert_f32_close(a: &[f32], b: &[f32], tol: f32) {
        assert_eq!(a.len(), b.len());
        for (idx, (&x, &y)) in a.iter().zip(b.iter()).enumerate() {
            assert!(
                (x - y).abs() <= tol,
                "mismatch at {idx}: avx2={x} scalar={y} diff={}",
                (x - y).abs()
            );
        }
    }

    fn assert_c32_close(a: &[Complex<f32>], b: &[Complex<f32>], tol: f32) {
        assert_eq!(a.len(), b.len());
        for (idx, (&x, &y)) in a.iter().zip(b.iter()).enumerate() {
            assert!(
                (x.re - y.re).abs() <= tol && (x.im - y.im).abs() <= tol,
                "mismatch at {idx}: avx2={x:?} scalar={y:?}"
            );
        }
    }

    #[test]
    fn avx2_matches_scalar_fir() {
        let taps_r: Vec<f32> = (0..37).map(|i| ((i as f32) * 0.13).sin()).collect();
        let taps_c: Vec<Complex<f32>> = (0..29)
            .map(|i| Complex::new(((i as f32) * 0.11).cos(), ((i as f32) * 0.17).sin()))
            .collect();
        let inp_r: Vec<f32> = (0..211).map(|i| ((i as f32) * 0.07).cos()).collect();
        let inp_c: Vec<Complex<f32>> = (0..211)
            .map(|i| Complex::new(((i as f32) * 0.05).sin(), ((i as f32) * 0.09).cos()))
            .collect();

        // Real-Real FIR
        let mut out_fast = vec![0.0f32; 175];
        let mut out_ref = vec![0.0f32; 175];
        let r1 = FirFilter::new(taps_r.clone()).filter(&inp_r, &mut out_fast);
        let r2 = FirFilter::new(ScalarOnlyTaps(taps_r.clone())).filter(&inp_r, &mut out_ref);
        assert_eq!(r1, r2);
        assert_f32_close(&out_fast, &out_ref, 1e-5);

        // Complex-Real FIR
        let mut out_fast = vec![Complex::new(0.0, 0.0); 175];
        let mut out_ref = vec![Complex::new(0.0, 0.0); 175];
        let r1 = FirFilter::new(taps_r.clone()).filter(&inp_c, &mut out_fast);
        let r2 = FirFilter::new(ScalarOnlyTaps(taps_r)).filter(&inp_c, &mut out_ref);
        assert_eq!(r1, r2);
        assert_c32_close(&out_fast, &out_ref, 1e-5);

        // Complex-Complex FIR
        let mut out_fast = vec![Complex::new(0.0, 0.0); 183];
        let mut out_ref = vec![Complex::new(0.0, 0.0); 183];
        let r1 = FirFilter::new(taps_c.clone()).filter(&inp_c, &mut out_fast);
        let r2 = FirFilter::new(ScalarOnlyTaps(taps_c)).filter(&inp_c, &mut out_ref);
        assert_eq!(r1, r2);
        assert_c32_close(&out_fast, &out_ref, 1e-5);
    }

    #[test]
    fn avx2_matches_scalar_decimating_fir() {
        let taps_r: Vec<f32> = (0..35).map(|i| ((i as f32) * 0.19).sin()).collect();
        let taps_c: Vec<Complex<f32>> = (0..25)
            .map(|i| Complex::new(((i as f32) * 0.13).cos(), ((i as f32) * 0.23).sin()))
            .collect();
        let inp_r: Vec<f32> = (0..257).map(|i| ((i as f32) * 0.06).cos()).collect();
        let inp_c: Vec<Complex<f32>> = (0..257)
            .map(|i| Complex::new(((i as f32) * 0.04).sin(), ((i as f32) * 0.08).cos()))
            .collect();

        for decim in [1, 2, 3, 5] {
            let mut out_fast = vec![0.0f32; 128];
            let mut out_ref = vec![0.0f32; 128];
            let r1 = DecimatingFirFilter::new(decim, taps_r.clone()).filter(&inp_r, &mut out_fast);
            let r2 = DecimatingFirFilter::new(decim, ScalarOnlyTaps(taps_r.clone()))
                .filter(&inp_r, &mut out_ref);
            assert_eq!(r1, r2);
            assert_f32_close(&out_fast[..r1.1], &out_ref[..r2.1], 1e-5);

            let mut out_fast = vec![Complex::new(0.0, 0.0); 128];
            let mut out_ref = vec![Complex::new(0.0, 0.0); 128];
            let r1 = DecimatingFirFilter::new(decim, taps_r.clone()).filter(&inp_c, &mut out_fast);
            let r2 = DecimatingFirFilter::new(decim, ScalarOnlyTaps(taps_r.clone()))
                .filter(&inp_c, &mut out_ref);
            assert_eq!(r1, r2);
            assert_c32_close(&out_fast[..r1.1], &out_ref[..r2.1], 1e-5);

            let mut out_fast = vec![Complex::new(0.0, 0.0); 128];
            let mut out_ref = vec![Complex::new(0.0, 0.0); 128];
            let r1 = DecimatingFirFilter::new(decim, taps_c.clone()).filter(&inp_c, &mut out_fast);
            let r2 = DecimatingFirFilter::new(decim, ScalarOnlyTaps(taps_c.clone()))
                .filter(&inp_c, &mut out_ref);
            assert_eq!(r1, r2);
            assert_c32_close(&out_fast[..r1.1], &out_ref[..r2.1], 1e-5);
        }
    }

    #[test]
    fn avx2_matches_scalar_polyphase_resampling_fir() {
        let inp_r: Vec<f32> = (0..263).map(|i| ((i as f32) * 0.05).cos()).collect();
        let inp_c: Vec<Complex<f32>> = (0..263)
            .map(|i| Complex::new(((i as f32) * 0.07).sin(), ((i as f32) * 0.11).cos()))
            .collect();

        for (interp, decim, n_taps) in [(3, 2, 33), (5, 3, 45), (2, 1, 18), (1, 3, 19)] {
            let taps_r: Vec<f32> = (0..n_taps).map(|i| ((i as f32) * 0.21).sin()).collect();

            let mut out_fast = vec![0.0f32; 512];
            let mut out_ref = vec![0.0f32; 512];
            let r1 = PolyphaseResamplingFir::new(interp, decim, taps_r.clone())
                .filter(&inp_r, &mut out_fast);
            let r2 = PolyphaseResamplingFir::new(interp, decim, ScalarOnlyTaps(taps_r.clone()))
                .filter(&inp_r, &mut out_ref);
            assert_eq!(r1, r2);
            assert_f32_close(&out_fast[..r1.1], &out_ref[..r2.1], 1e-5);

            let mut out_fast = vec![Complex::new(0.0, 0.0); 512];
            let mut out_ref = vec![Complex::new(0.0, 0.0); 512];
            let r1 = PolyphaseResamplingFir::new(interp, decim, taps_r.clone())
                .filter(&inp_c, &mut out_fast);
            let r2 = PolyphaseResamplingFir::new(interp, decim, ScalarOnlyTaps(taps_r))
                .filter(&inp_c, &mut out_ref);
            assert_eq!(r1, r2);
            assert_c32_close(&out_fast[..r1.1], &out_ref[..r2.1], 1e-5);
        }
    }
}
