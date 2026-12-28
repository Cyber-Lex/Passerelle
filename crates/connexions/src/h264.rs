//! Décodeur H.264 du système. Rend les plans YUV : AVC444 en combine deux, et IronRDP les convertit comme le veut la norme.
use crate::image::Decoder;

/// Sans décodeur, inutile de proposer le H.264.
pub(crate) fn available() -> bool {
    decoder().is_some()
}

/// `None` : le serveur emploiera les autres codecs.
#[cfg(target_os = "macos")]
pub(crate) fn decoder() -> Option<Decoder> {
    Some(Box::new(mac::VideoToolbox::default()))
}

#[cfg(windows)]
pub(crate) fn decoder() -> Option<Decoder> {
    ironrdp_client::h264::H264DecoderFactory::platform_default()?.create()
}

/// La bibliothèque OpenH264 de la distribution, si elle est installée : Passerelle n'en livre pas de copie.
#[cfg(target_os = "linux")]
pub(crate) fn decoder() -> Option<Decoder> {
    linux::OpenH264::new().map(|d| Box::new(d) as _)
}

#[cfg(target_os = "linux")]
mod linux {
    use ironrdp_egfx::decode::{
        DecodedFrame, DecoderError, DecoderResult, H264Decoder, Yuv420Frame,
    };
    use openh264::{OpenH264API, decoder, formats::YUVSource};

    pub struct OpenH264(decoder::Decoder);

    impl OpenH264 {
        pub fn new() -> Option<Self> {
            let api = ["libopenh264.so.8", "libopenh264.so.7"]
                .into_iter()
                // SAFETY: bibliothèque du système, aux versions dont l'interface est celle attendue.
                .find_map(|name| unsafe { OpenH264API::from_blob_path_unchecked(name) }.ok())?;
            decoder::Decoder::with_api_config(api, Default::default())
                .ok()
                .map(Self)
        }
    }

    impl H264Decoder for OpenH264 {
        fn decode(&mut self, data: &[u8]) -> DecoderResult<DecodedFrame> {
            Ok(self.decode_yuv420(data)?.to_rgba())
        }
        fn supports_yuv420(&self) -> bool {
            true
        }
        fn decode_yuv420(&mut self, data: &[u8]) -> DecoderResult<Yuv420Frame> {
            let mut out = Yuv420Frame::default();
            self.decode_yuv420_into(data, &mut out)?;
            Ok(out)
        }
        fn decode_yuv420_into(&mut self, data: &[u8], out: &mut Yuv420Frame) -> DecoderResult<()> {
            let image = self
                .0
                .decode(data)
                .map_err(|e| DecoderError::new("décodage H.264", e))?
                .ok_or_else(|| DecoderError::msg("aucune image dans ce message"))?;
            let small = |n: usize| {
                u16::try_from(n).map_err(|e| DecoderError::new("image H.264 trop grande", e))
            };
            let ((w, h), (luma, chroma, _)) = (image.dimensions(), image.strides());
            let (y, u, v) = (image.y(), image.u(), image.v());
            out.refill(small(w)?, small(h)?, y, luma, u, v, chroma)
        }
        fn reset(&mut self) {
            if let Some(new) = Self::new() {
                *self = new;
            }
        }
    }
}

/// Découpe un flux Annexe B en unités, sans leurs codes de départ.
#[cfg(any(target_os = "macos", test))]
fn units(data: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= data.len() {
        if data[i..].starts_with(&[0, 0, 1]) {
            starts.push((i, i + 3));
            i += 3;
        } else {
            i += 1;
        }
    }
    let ends = starts.iter().skip(1).map(|s| s.0).chain([data.len()]);
    starts
        .iter()
        .zip(ends)
        .map(|(s, end)| {
            let unit = &data[s.1..end];
            // Le zéro d'un code à quatre octets, ou le bourrage : une unité ne finit jamais par zéro.
            let len = unit.iter().rposition(|b| *b != 0).map_or(0, |n| n + 1);
            &unit[..len]
        })
        .filter(|u| !u.is_empty())
        .collect()
}

#[cfg(target_os = "macos")]
mod mac {
    use super::units;
    use ironrdp_egfx::decode::{
        DecodedFrame, DecoderError, DecoderResult, H264Decoder, Yuv420Frame,
    };
    use objc2_core_foundation::{CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType};
    use objc2_core_media::{
        CMBlockBuffer, CMFormatDescription, CMSampleBuffer, CMTime,
        CMVideoFormatDescriptionCreateFromH264ParameterSets, kCMBlockBufferAssureMemoryNowFlag,
        kCMFormatDescriptionExtension_FullRangeVideo,
    };
    use objc2_core_video::{
        CVImageBuffer, CVPixelBufferGetBaseAddressOfPlane, CVPixelBufferGetBytesPerRowOfPlane,
        CVPixelBufferGetHeight, CVPixelBufferGetPlaneCount, CVPixelBufferGetWidth,
        CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress,
        kCVPixelBufferPixelFormatTypeKey, kCVPixelFormatType_420YpCbCr8BiPlanarFullRange,
        kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
    };
    use objc2_video_toolbox::{
        VTDecodeFrameFlags, VTDecodeInfoFlags, VTDecompressionOutputCallbackRecord,
        VTDecompressionSession,
    };
    use std::{ffi::c_void, ptr::NonNull};

    #[derive(Default)]
    pub struct VideoToolbox {
        sets: [Vec<u8>; 2],
        session: Option<(
            CFRetained<VTDecompressionSession>,
            CFRetained<CMFormatDescription>,
        )>,
        buffer: Vec<u8>,
        chroma: [Vec<u8>; 2],
    }
    // Ces objets s'emploient d'un seul fil à la fois ; le décodeur est cédé en entier au fil de l'image.
    unsafe impl Send for VideoToolbox {}

    fn check(what: &str, status: i32) -> DecoderResult<()> {
        if status == 0 {
            Ok(())
        } else {
            Err(DecoderError::msg(format!("{what} : erreur {status}")))
        }
    }

    /// Appelé avant le retour de `decode_frame` : le décodage demandé n'est pas asynchrone.
    unsafe extern "C-unwind" fn done(
        _: *mut c_void,
        out: *mut c_void,
        status: i32,
        _: VTDecodeInfoFlags,
        image: *mut CVImageBuffer,
        _: CMTime,
        _: CMTime,
    ) {
        // SAFETY: `out` est le `Option` passé par `picture`, encore vivant ; `image` est nul ou valide, et retenu ici.
        unsafe {
            if status == 0
                && let Some(image) = NonNull::new(image)
            {
                *out.cast::<Option<CFRetained<CVImageBuffer>>>() = Some(CFRetained::retain(image));
            }
        }
    }

    impl VideoToolbox {
        fn open(&mut self) -> DecoderResult<()> {
            self.close();
            if self.sets.iter().any(Vec::is_empty) {
                return Err(DecoderError::msg("flux H.264 sans ses réglages"));
            }
            let mut pointers = self.sets.each_ref().map(|s| NonNull::from(&s[0]));
            let mut sizes = self.sets.each_ref().map(Vec::len);
            let mut format = std::ptr::null();
            // SAFETY: les deux réglages restent en place pendant l'appel ; les sorties sont vérifiées ensuite.
            unsafe {
                let status = CMVideoFormatDescriptionCreateFromH264ParameterSets(
                    None,
                    2,
                    NonNull::from(&mut pointers[0]),
                    NonNull::from(&mut sizes[0]),
                    4,
                    NonNull::from(&mut format),
                );
                check("format H.264", status)?;
                let format = NonNull::new(format.cast_mut())
                    .ok_or_else(|| DecoderError::msg("format H.264 vide"))?;
                let format = CFRetained::from_raw(format);
                // Même plage que le flux, pour recevoir ses valeurs telles quelles : c'est IronRDP qui fait la couleur.
                let full = format
                    .extension(kCMFormatDescriptionExtension_FullRangeVideo)
                    .is_some_and(|v| v.downcast_ref::<CFBoolean>().is_some_and(|b| b.as_bool()));
                let kind = if full {
                    kCVPixelFormatType_420YpCbCr8BiPlanarFullRange
                } else {
                    kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange
                };
                let kind = CFNumber::new_i64(kind.into());
                let key: &CFString = kCVPixelBufferPixelFormatTypeKey;
                let wanted = CFDictionary::<CFString, CFType>::from_slices(&[key], &[&**kind]);
                let record = VTDecompressionOutputCallbackRecord {
                    decompressionOutputCallback: Some(done),
                    decompressionOutputRefCon: std::ptr::null_mut(),
                };
                let mut session = std::ptr::null_mut();
                let status = VTDecompressionSession::create(
                    None,
                    &format,
                    None,
                    Some(wanted.as_opaque()),
                    &record,
                    NonNull::from(&mut session),
                );
                check("décodeur VideoToolbox", status)?;
                let session = NonNull::new(session)
                    .ok_or_else(|| DecoderError::msg("décodeur VideoToolbox vide"))?;
                self.session = Some((CFRetained::from_raw(session), format));
            }
            Ok(())
        }

        fn close(&mut self) {
            if let Some((session, _)) = self.session.take() {
                // SAFETY: aucune image n'est en cours, tout est synchrone.
                unsafe { session.invalidate() };
            }
        }

        fn picture(&mut self, data: &[u8]) -> DecoderResult<CFRetained<CVImageBuffer>> {
            self.buffer.clear();
            for unit in units(data) {
                let set = match unit[0] & 31 {
                    7 => 0,
                    8 => 1,
                    // Délimiteur et informations facultatives : VideoToolbox n'en a pas besoin.
                    6 | 9 => continue,
                    _ => {
                        let len = u32::try_from(unit.len())
                            .map_err(|e| DecoderError::new("unité trop longue", e))?;
                        self.buffer.extend(len.to_be_bytes());
                        self.buffer.extend(unit);
                        continue;
                    }
                };
                if self.sets[set] != unit {
                    self.sets[set] = unit.to_vec();
                    self.close();
                }
            }
            if self.buffer.is_empty() {
                return Err(DecoderError::msg("aucune image dans ce message"));
            }
            if self.session.is_none() {
                self.open()?;
            }
            let (session, format) = self.session.as_ref().unwrap();
            let mut out: Option<CFRetained<CVImageBuffer>> = None;
            // SAFETY: les données sont copiées dans un bloc du système avant le décodage, qui finit avant le retour ;
            // `out` vit jusque-là.
            unsafe {
                let mut block = std::ptr::null_mut();
                let status = CMBlockBuffer::create_with_memory_block(
                    None,
                    std::ptr::null_mut(),
                    self.buffer.len(),
                    None,
                    std::ptr::null(),
                    0,
                    self.buffer.len(),
                    kCMBlockBufferAssureMemoryNowFlag,
                    NonNull::from(&mut block),
                );
                check("mémoire de l'image", status)?;
                let block = NonNull::new(block).ok_or_else(|| DecoderError::msg("mémoire"))?;
                let block = CFRetained::from_raw(block);
                let source = NonNull::from(&self.buffer[0]).cast();
                let status =
                    CMBlockBuffer::replace_data_bytes(source, &block, 0, self.buffer.len());
                check("copie de l'image", status)?;
                let mut sample = std::ptr::null_mut();
                let size = self.buffer.len();
                let status = CMSampleBuffer::create_ready(
                    None,
                    Some(&block),
                    Some(format),
                    1,
                    0,
                    std::ptr::null(),
                    1,
                    &size,
                    NonNull::from(&mut sample),
                );
                check("échantillon", status)?;
                let sample =
                    NonNull::new(sample).ok_or_else(|| DecoderError::msg("échantillon"))?;
                let sample = CFRetained::from_raw(sample);
                let status = session.decode_frame(
                    &sample,
                    VTDecodeFrameFlags(0),
                    (&raw mut out).cast(),
                    std::ptr::null_mut(),
                );
                if status != 0 {
                    // Le Mac peut retirer le décodeur (mise en veille) : il est recréé à l'image suivante.
                    self.close();
                }
                check("décodage H.264", status)?;
            }
            out.ok_or_else(|| DecoderError::msg("image H.264 perdue"))
        }
    }

    impl H264Decoder for VideoToolbox {
        fn decode(&mut self, data: &[u8]) -> DecoderResult<DecodedFrame> {
            Ok(self.decode_yuv420(data)?.to_rgba())
        }
        fn supports_yuv420(&self) -> bool {
            true
        }
        fn decode_yuv420(&mut self, data: &[u8]) -> DecoderResult<Yuv420Frame> {
            let mut out = Yuv420Frame::default();
            self.decode_yuv420_into(data, &mut out)?;
            Ok(out)
        }
        fn decode_yuv420_into(&mut self, data: &[u8], out: &mut Yuv420Frame) -> DecoderResult<()> {
            let image = self.picture(data)?;
            let (w, h) = (
                CVPixelBufferGetWidth(&image),
                CVPixelBufferGetHeight(&image),
            );
            let small = |n: usize| {
                u16::try_from(n).map_err(|e| DecoderError::new("image H.264 trop grande", e))
            };
            let (width, height) = (small(w)?, small(h)?);
            // SAFETY: l'image est verrouillée pendant la lecture, et les plans font `pas × lignes` octets.
            unsafe {
                let flags = CVPixelBufferLockFlags::ReadOnly;
                check(
                    "accès à l'image",
                    CVPixelBufferLockBaseAddress(&image, flags),
                )?;
                let plane = |i: usize, rows: usize| {
                    let base = CVPixelBufferGetBaseAddressOfPlane(&image, i).cast::<u8>();
                    let step = CVPixelBufferGetBytesPerRowOfPlane(&image, i);
                    (!base.is_null()).then(|| (std::slice::from_raw_parts(base, step * rows), step))
                };
                let planes = (CVPixelBufferGetPlaneCount(&image) == 2)
                    .then(|| plane(0, h).zip(plane(1, h.div_ceil(2))))
                    .flatten();
                let result = match planes {
                    Some(((y, luma), (uv, step))) => {
                        let half = w.div_ceil(2);
                        let [u, v] = &mut self.chroma;
                        u.resize(half * h.div_ceil(2), 0);
                        v.resize(half * h.div_ceil(2), 0);
                        let rows = u.chunks_exact_mut(half).zip(v.chunks_exact_mut(half));
                        for ((u, v), row) in rows.zip(uv.chunks_exact(step)) {
                            for ((u, v), pair) in u.iter_mut().zip(v).zip(row.as_chunks::<2>().0) {
                                (*u, *v) = (pair[0], pair[1]);
                            }
                        }
                        out.refill(width, height, y, luma, u, v, half)
                    }
                    None => Err(DecoderError::msg("plans H.264 inattendus")),
                };
                CVPixelBufferUnlockBaseAddress(&image, flags);
                result
            }
        }
        fn reset(&mut self) {
            self.close();
            self.sets = Default::default();
        }
    }

    impl Drop for VideoToolbox {
        fn drop(&mut self) {
            self.close();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::units;

    #[test]
    fn annex_b_is_cut_at_both_kinds_of_start_codes() {
        let data = [
            0, 0, 0, 1, 0x67, 1, 2, 0, 0, 1, 0x68, 3, 0, 0, 0, 1, 0x65, 0, 0, 3, 9,
        ];
        assert_eq!(
            units(&data),
            [&[0x67, 1, 2][..], &[0x68, 3], &[0x65, 0, 0, 3, 9]]
        );
        assert!(units(&[1, 2, 3]).is_empty() && units(&[]).is_empty());
    }
}
