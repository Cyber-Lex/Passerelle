//! Le dossier partagé en RDP : celui d'IronRDP, dont les listes de fichiers sont complétées.
//! Windows 11 les demande dans un format qu'il refuse, et il y donne la date d'accès pour celle de modification.
use ironrdp_core::impl_as_any;
use ironrdp_pdu::{PduResult, encode_err};
use ironrdp_rdpdr::{
    RdpdrBackend, RdpdrBackendFactory, RdpdrBackendFactoryResult, RdpdrBackendProduct, RdpdrDrive,
    pdu::{
        efs::{
            DeviceControlRequest, FileInformationClassLevel as Level, ServerDeviceAnnounceResponse,
            ServerDriveIoRequest,
        },
        esc::{ScardCall, ScardIoCtlCode},
    },
};
use ironrdp_rdpdr_native::backend::NixRdpdrBackend;
use ironrdp_svc::SvcMessage;

#[derive(Debug)]
struct Folder(NixRdpdrBackend);
impl_as_any!(Folder);

pub struct Factory(pub String);

impl RdpdrBackendFactory for Factory {
    fn build_rdpdr_backend(&self) -> RdpdrBackendFactoryResult<RdpdrBackendProduct> {
        Ok(RdpdrBackendProduct::new(
            Box::new(Folder(NixRdpdrBackend::new(self.0.clone()))),
            vec![RdpdrDrive::new(1, "Passerelle".into())],
        ))
    }
}

/// Passe une réponse du format « Both », le seul qu'IronRDP connaisse, au format demandé (MS-FSCC 2.4).
/// En-têtes sur 20 octets, puis les dates à 28, la taille de l'extension à 84, le nom court à 88 et le nom à 113.
fn translate(mut b: Vec<u8>, asked: Level) -> Vec<u8> {
    if b.len() < 113 {
        return b; // un refus ou la fin de la liste
    }
    b.copy_within(44..60, 36); // accès et modification, décalés d'une place
    let start = match asked {
        Level::FILE_DIRECTORY_INFORMATION => 84,
        Level::FILE_FULL_DIRECTORY_INFORMATION => 88,
        _ => return b,
    };
    b.drain(start..113);
    let length = (b.len() - 20) as u32;
    b[16..20].copy_from_slice(&length.to_le_bytes());
    b
}

impl RdpdrBackend for Folder {
    fn reset(&mut self) -> PduResult<()> {
        self.0.reset()
    }
    fn handle_server_device_announce_response(
        &mut self,
        pdu: ServerDeviceAnnounceResponse,
    ) -> PduResult<()> {
        self.0.handle_server_device_announce_response(pdu)
    }
    fn handle_scard_call(
        &mut self,
        req: DeviceControlRequest<ScardIoCtlCode>,
        call: ScardCall,
    ) -> PduResult<Vec<SvcMessage>> {
        self.0.handle_scard_call(req, call)
    }
    fn handle_drive_io_request(&mut self, req: ServerDriveIoRequest) -> PduResult<Vec<SvcMessage>> {
        let ServerDriveIoRequest::ServerDriveQueryDirectoryRequest(mut query) = req else {
            return self.0.handle_drive_io_request(req);
        };
        let asked = query.file_info_class_lvl.clone();
        if [
            Level::FILE_DIRECTORY_INFORMATION,
            Level::FILE_FULL_DIRECTORY_INFORMATION,
        ]
        .contains(&asked)
        {
            query.file_info_class_lvl = Level::FILE_BOTH_DIRECTORY_INFORMATION;
        }
        self.0
            .handle_drive_io_request(ServerDriveIoRequest::ServerDriveQueryDirectoryRequest(
                query,
            ))?
            .into_iter()
            .map(|m| {
                let bytes = m.encode_unframed_pdu().map_err(|e| encode_err!(e))?;
                Ok(translate(bytes, asked.clone()).into())
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ironrdp_rdpdr::pdu::efs::*;

    /// La première réponse à une recherche dans le dossier, au format demandé.
    fn list(folder: &str, level: Level) -> Vec<u8> {
        let request = |major_function, minor_function| DeviceIoRequest {
            device_id: 1,
            file_id: 0,
            completion_id: 1,
            major_function,
            minor_function,
        };
        let open = ServerDriveIoRequest::ServerCreateDriveRequest(DeviceCreateRequest {
            device_io_request: request(MajorFunction::Create, MinorFunction::from(0)),
            desired_access: DesiredAccess::FILE_READ_ATTRIBUTES,
            allocation_size: 0,
            file_attributes: FileAttributes::empty(),
            shared_access: SharedAccess::empty(),
            create_disposition: CreateDisposition::FILE_OPEN,
            create_options: CreateOptions::empty(),
            path: "\\".into(),
        });
        let search = ServerDriveIoRequest::ServerDriveQueryDirectoryRequest(
            ServerDriveQueryDirectoryRequest {
                device_io_request: request(
                    MajorFunction::DirectoryControl,
                    MinorFunction::IRP_MN_QUERY_DIRECTORY,
                ),
                file_info_class_lvl: level,
                initial_query: 1,
                path: "\\*.txt".into(),
            },
        );
        let mut folder = Folder(NixRdpdrBackend::new(folder.into()));
        folder.handle_drive_io_request(open).unwrap();
        let answer = folder.handle_drive_io_request(search).unwrap();
        answer[0].encode_unframed_pdu().unwrap()
    }

    #[test]
    fn windows_11_can_list_the_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let file = std::fs::File::create(tmp.path().join("été.txt")).unwrap();
        file.set_len(5).unwrap();
        let modified = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
        file.set_modified(modified).unwrap();
        for (level, name_at) in [
            (Level::FILE_DIRECTORY_INFORMATION, 64),
            (Level::FILE_FULL_DIRECTORY_INFORMATION, 68),
            (Level::FILE_BOTH_DIRECTORY_INFORMATION, 93),
        ] {
            let b = list(&tmp.path().to_string_lossy(), level);
            assert_eq!(b[16..20], ((b.len() - 20) as u32).to_le_bytes());
            let data = &b[20..];
            assert_eq!(data[24..32], 126_444_736_000_000_000_i64.to_le_bytes());
            assert_eq!(data[40..48], 5_i64.to_le_bytes());
            let name: Vec<u8> = "été.txt"
                .encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect();
            assert_eq!(data[60..64], (name.len() as u32).to_le_bytes());
            assert_eq!(data[name_at..], name);
        }
    }
}
