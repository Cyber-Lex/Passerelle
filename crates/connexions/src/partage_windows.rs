//! Le dossier partagé en RDP sous Windows : celui d'IronRDP, qui refuse les chemins à barres obliques.
//! xrdp en envoie pour ouvrir, créer, renommer et supprimer (« /dossier/fichier ») ; le client de Microsoft les accepte.
use ironrdp_core::impl_as_any;
use ironrdp_pdu::PduResult;
use ironrdp_rdpdr::{
    RdpdrBackend, RdpdrBackendFactory, RdpdrBackendFactoryResult, RdpdrBackendProduct, RdpdrDrive,
    pdu::{
        efs::{
            DesiredAccess, DeviceControlRequest, FileInformationClass,
            ServerDeviceAnnounceResponse, ServerDriveIoRequest as Request,
        },
        esc::{ScardCall, ScardIoCtlCode},
    },
};
use ironrdp_rdpdr_native::{RedirectedDrive, WindowsRdpdrBackendFactory};
use ironrdp_svc::SvcMessage;

#[derive(Debug)]
struct Folder(Box<dyn RdpdrBackend>);
impl_as_any!(Folder);

pub struct Factory(WindowsRdpdrBackendFactory);

impl Factory {
    pub fn new(folder: &str) -> Result<Self, crate::Error> {
        RedirectedDrive::new(1, "Passerelle", folder.replace('/', "\\"), false)
            .map(|drive| Self(WindowsRdpdrBackendFactory::new(drive)))
            .map_err(|e| format!("Dossier partagé {folder} : {e}").into())
    }
}

impl RdpdrBackendFactory for Factory {
    fn build_rdpdr_backend(&self) -> RdpdrBackendFactoryResult<RdpdrBackendProduct> {
        Ok(RdpdrBackendProduct::new(
            Box::new(Folder(Box::new(self.0.build()))),
            vec![RdpdrDrive::new(1, "Passerelle".into())],
        ))
    }
}

/// Avant les contrôles d'IronRDP, qui refusent ensuite « .. » et ce qui sort du dossier.
fn adapt(mut req: Request) -> Request {
    let path = match &mut req {
        Request::ServerCreateDriveRequest(r) => {
            // Pour supprimer, xrdp ouvre ainsi sans demander le droit d'effacer, que Windows exige.
            let looks = DesiredAccess::FILE_READ_ATTRIBUTES | DesiredAccess::SYNCHRONIZE;
            if r.path.starts_with('/') && r.desired_access == looks {
                r.desired_access |= DesiredAccess::DELETE;
            }
            &mut r.path
        }
        Request::ServerDriveSetInformationRequest(r) => match &mut r.set_buffer {
            FileInformationClass::Rename(r) => &mut r.file_name,
            _ => return req,
        },
        _ => return req,
    };
    *path = path.replace('/', "\\");
    req
}

impl RdpdrBackend for Folder {
    fn supports_drive_security(&self) -> bool {
        self.0.supports_drive_security()
    }
    fn reset(&mut self) -> PduResult<()> {
        self.0.reset()
    }
    fn restore_drive(&mut self, id: u32) -> PduResult<()> {
        self.0.restore_drive(id)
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
    fn handle_drive_io_request(&mut self, req: Request) -> PduResult<Vec<SvcMessage>> {
        self.0.handle_drive_io_request(adapt(req))
    }
    fn poll_deferred_messages(&mut self) -> PduResult<Vec<SvcMessage>> {
        self.0.poll_deferred_messages()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ironrdp_rdpdr::pdu::efs::*;

    fn ask(folder: &mut Folder, req: Request) -> Vec<u8> {
        let answer = folder.handle_drive_io_request(req).unwrap();
        answer[0].encode_unframed_pdu().unwrap()
    }
    fn number(answer: &[u8], at: usize) -> u32 {
        u32::from_le_bytes(answer[at..at + 4].try_into().unwrap())
    }
    fn request(major_function: MajorFunction, file_id: u32) -> DeviceIoRequest {
        DeviceIoRequest {
            device_id: 1,
            file_id,
            completion_id: 1,
            major_function,
            minor_function: MinorFunction::from(0),
        }
    }

    /// Le code de la réponse, puis le numéro du fichier ouvert.
    fn open(folder: &mut Folder, path: &str) -> (u32, u32) {
        let req = Request::ServerCreateDriveRequest(DeviceCreateRequest {
            device_io_request: request(MajorFunction::Create, 0),
            desired_access: DesiredAccess::FILE_READ_ATTRIBUTES | DesiredAccess::SYNCHRONIZE,
            allocation_size: 0,
            file_attributes: FileAttributes::empty(),
            shared_access: SharedAccess::FILE_SHARE_READ,
            create_disposition: CreateDisposition::FILE_OPEN,
            create_options: CreateOptions::empty(),
            path: path.into(),
        });
        let answer = ask(folder, req);
        (number(&answer, 12), number(&answer, 16))
    }

    #[test]
    fn slashes_are_accepted_but_stay_in_the_folder() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("dehors.txt"), "non").unwrap();
        std::fs::create_dir_all(tmp.path().join("prêté/sous")).unwrap();
        std::fs::write(tmp.path().join("prêté/sous/a.txt"), "oui").unwrap();
        let factory = Factory::new(&tmp.path().join("prêté").to_string_lossy()).unwrap();
        let mut folder = Folder(Box::new(factory.0.build()));
        folder.restore_drive(1).unwrap();
        for bad in [
            "/../dehors.txt",
            "/sous/../../dehors.txt",
            "//localhost/C$",
            "/C:/Windows",
        ] {
            assert_ne!(open(&mut folder, bad).0, 0, "{bad}");
        }
        let (status, id) = open(&mut folder, "/sous/a.txt");
        assert_eq!(status, 0);
        let delete = Request::ServerDriveSetInformationRequest(ServerDriveSetInformationRequest {
            device_io_request: request(MajorFunction::SetInformation, id),
            set_buffer: FileInformationClass::Disposition(FileDispositionInformation {
                delete_pending: 1,
            }),
        });
        assert_eq!(number(&ask(&mut folder, delete), 12), 0);
        let close = Request::DeviceCloseRequest(DeviceCloseRequest {
            device_io_request: request(MajorFunction::Close, id),
        });
        ask(&mut folder, close);
        assert!(!tmp.path().join("prêté/sous/a.txt").exists());
    }
}
