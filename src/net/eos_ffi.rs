use libloading::Library;
use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_void};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub const EOS_TRUE: i32 = 1;
pub const EOS_FALSE: i32 = 0;

pub const EOS_RESULT_SUCCESS: i32 = 0;
pub const EOS_RESULT_INVALID_USER: i32 = 3;
pub const EOS_RESULT_INVALID_PARAMETERS: i32 = 10;
pub const EOS_RESULT_ALREADY_CONFIGURED: i32 = 15;
pub const EOS_RESULT_LIMIT_EXCEEDED: i32 = 22;
pub const EOS_RESULT_DUPLICATE_NOT_ALLOWED: i32 = 24;

pub const EOS_INITIALIZE_API_LATEST: i32 = 5;
pub const EOS_PLATFORM_OPTIONS_API_LATEST: i32 = 15;
pub const EOS_PF_DISABLE_OVERLAY: u64 = 0x00002;
pub const EOS_PF_DISABLE_SOCIAL_OVERLAY: u64 = 0x00004;

pub const EOS_CONNECT_CREDENTIALS_API_LATEST: i32 = 1;
pub const EOS_CONNECT_USERLOGININFO_API_LATEST: i32 = 2;
pub const EOS_CONNECT_LOGIN_API_LATEST: i32 = 2;
pub const EOS_CONNECT_CREATEUSER_API_LATEST: i32 = 1;
pub const EOS_CONNECT_CREATEDEVICEID_API_LATEST: i32 = 1;
pub const EOS_CONNECT_ADDNOTIFYAUTHEXPIRATION_API_LATEST: i32 = 1;
pub const EOS_ECT_DEVICEID_ACCESS_TOKEN: i32 = 10;

pub const EOS_P2P_MAX_PACKET_SIZE: usize = 1170;
pub const EOS_P2P_SOCKETID_API_LATEST: i32 = 1;
pub const EOS_P2P_SOCKETID_SOCKETNAME_SIZE: usize = 33;
pub const EOS_P2P_SENDPACKET_API_LATEST: i32 = 3;
pub const EOS_P2P_GETNEXTRECEIVEDPACKETSIZE_API_LATEST: i32 = 2;
pub const EOS_P2P_RECEIVEPACKET_API_LATEST: i32 = 2;
pub const EOS_P2P_ADDNOTIFYPEERCONNECTIONREQUEST_API_LATEST: i32 = 1;
pub const EOS_P2P_ADDNOTIFYPEERCONNECTIONESTABLISHED_API_LATEST: i32 = 1;
pub const EOS_P2P_ADDNOTIFYPEERCONNECTIONINTERRUPTED_API_LATEST: i32 = 1;
pub const EOS_P2P_ADDNOTIFYPEERCONNECTIONCLOSED_API_LATEST: i32 = 1;
pub const EOS_P2P_ADDNOTIFYINCOMINGPACKETQUEUEFULL_API_LATEST: i32 = 1;
pub const EOS_P2P_ACCEPTCONNECTION_API_LATEST: i32 = 1;
pub const EOS_P2P_CLOSECONNECTION_API_LATEST: i32 = 1;
pub const EOS_P2P_CLOSECONNECTIONS_API_LATEST: i32 = 1;
pub const EOS_P2P_SETRELAYCONTROL_API_LATEST: i32 = 1;
pub const EOS_P2P_SETPACKETQUEUESIZE_API_LATEST: i32 = 1;
pub const EOS_P2P_GETPACKETQUEUEINFO_API_LATEST: i32 = 1;

pub const EOS_PR_UNRELIABLE_UNORDERED: i32 = 0;
pub const EOS_PR_RELIABLE_ORDERED: i32 = 2;
pub const EOS_RC_ALLOW_RELAYS: i32 = 1;
pub const EOS_RC_FORCE_RELAYS: i32 = 2;

pub const EOS_SESSIONS_CREATESESSIONMODIFICATION_API_LATEST: i32 = 5;
pub const EOS_SESSIONS_UPDATESESSIONMODIFICATION_API_LATEST: i32 = 1;
pub const EOS_SESSIONS_UPDATESESSION_API_LATEST: i32 = 1;
pub const EOS_SESSIONS_DESTROYSESSION_API_LATEST: i32 = 1;
pub const EOS_SESSIONS_CREATESESSIONSEARCH_API_LATEST: i32 = 1;
pub const EOS_SESSIONMODIFICATION_SETHOSTADDRESS_API_LATEST: i32 = 1;
pub const EOS_SESSIONMODIFICATION_SETPERMISSIONLEVEL_API_LATEST: i32 = 1;
pub const EOS_SESSIONMODIFICATION_SETJOININPROGRESSALLOWED_API_LATEST: i32 = 1;
pub const EOS_SESSIONMODIFICATION_SETINVITESALLOWED_API_LATEST: i32 = 1;
pub const EOS_SESSIONMODIFICATION_SETMAXPLAYERS_API_LATEST: i32 = 1;
pub const EOS_SESSIONMODIFICATION_ADDATTRIBUTE_API_LATEST: i32 = 2;
pub const EOS_SESSIONS_ATTRIBUTEDATA_API_LATEST: i32 = 1;
pub const EOS_SESSIONSEARCH_SETMAXRESULTS_API_LATEST: i32 = 1;
pub const EOS_SESSIONSEARCH_FIND_API_LATEST: i32 = 2;
pub const EOS_SESSIONSEARCH_GETSEARCHRESULTCOUNT_API_LATEST: i32 = 1;
pub const EOS_SESSIONSEARCH_COPYSEARCHRESULTBYINDEX_API_LATEST: i32 = 1;
pub const EOS_SESSIONSEARCH_SETPARAMETER_API_LATEST: i32 = 1;
pub const EOS_SESSIONDETAILS_COPYINFO_API_LATEST: i32 = 1;
pub const EOS_SESSIONDETAILS_COPYSESSIONATTRIBUTEBYKEY_API_LATEST: i32 = 1;

pub const EOS_AT_BOOLEAN: i32 = 0;
pub const EOS_AT_INT64: i32 = 1;
pub const EOS_AT_STRING: i32 = 3;
pub const EOS_CO_EQUAL: i32 = 0;
pub const EOS_OSPF_PUBLIC_ADVERTISED: i32 = 0;
pub const EOS_SAAT_ADVERTISE: i32 = 1;
pub const EOS_SESSIONS_MAX_SEARCH_RESULTS: u32 = 200;

pub type EosHPlatform = *mut c_void;
pub type EosHConnect = *mut c_void;
pub type EosHP2P = *mut c_void;
pub type EosHSessions = *mut c_void;
pub type EosHSessionModification = *mut c_void;
pub type EosHSessionDetails = *mut c_void;
pub type EosHSessionSearch = *mut c_void;
pub type EosProductUserId = *mut c_void;
pub type EosContinuanceToken = *mut c_void;
pub type EosNotificationId = u64;

#[repr(C)]
pub struct EosInitializeOptions {
    pub api_version: i32,
    pub allocate_memory_function: *const c_void,
    pub reallocate_memory_function: *const c_void,
    pub release_memory_function: *const c_void,
    pub product_name: *const c_char,
    pub product_version: *const c_char,
    pub reserved: *mut c_void,
    pub system_initialize_options: *mut c_void,
    pub override_thread_affinity: *mut c_void,
}

#[repr(C)]
pub struct EosPlatformClientCredentials {
    pub client_id: *const c_char,
    pub client_secret: *const c_char,
}

#[repr(C)]
pub struct EosPlatformOptions {
    pub api_version: i32,
    pub reserved: *mut c_void,
    pub product_id: *const c_char,
    pub sandbox_id: *const c_char,
    pub client_credentials: EosPlatformClientCredentials,
    pub is_server: i32,
    pub encryption_key: *const c_char,
    pub override_country_code: *const c_char,
    pub override_locale_code: *const c_char,
    pub deployment_id: *const c_char,
    pub flags: u64,
    pub cache_directory: *const c_char,
    pub tick_budget_in_milliseconds: u32,
    pub rtc_options: *const c_void,
    pub integrated_platform_options_container_handle: *mut c_void,
    pub system_specific_options: *const c_void,
    pub task_network_timeout_seconds: *mut f64,
}

#[repr(C)]
pub struct EosLogMessage {
    pub category: *const c_char,
    pub message: *const c_char,
    pub level: i32,
}

pub type EosLogMessageFunc = unsafe extern "system" fn(message: *const EosLogMessage);

#[repr(C)]
pub struct EosConnectCredentials {
    pub api_version: i32,
    pub token: *const c_char,
    pub cred_type: i32,
}

#[repr(C)]
pub struct EosConnectUserLoginInfo {
    pub api_version: i32,
    pub display_name: *const c_char,
    pub nsa_id_token: *const c_char,
}

#[repr(C)]
pub struct EosConnectLoginOptions {
    pub api_version: i32,
    pub credentials: *const EosConnectCredentials,
    pub user_login_info: *const EosConnectUserLoginInfo,
}

#[repr(C)]
pub struct EosConnectLoginCallbackInfo {
    pub result_code: i32,
    pub client_data: *mut c_void,
    pub local_user_id: EosProductUserId,
    pub continuance_token: EosContinuanceToken,
}

#[repr(C)]
pub struct EosConnectCreateUserOptions {
    pub api_version: i32,
    pub continuance_token: EosContinuanceToken,
}

#[repr(C)]
pub struct EosConnectCreateUserCallbackInfo {
    pub result_code: i32,
    pub client_data: *mut c_void,
    pub local_user_id: EosProductUserId,
}

#[repr(C)]
pub struct EosConnectCreateDeviceIdOptions {
    pub api_version: i32,
    pub device_model: *const c_char,
}

#[repr(C)]
pub struct EosConnectCreateDeviceIdCallbackInfo {
    pub result_code: i32,
    pub client_data: *mut c_void,
}

#[repr(C)]
pub struct EosConnectAddNotifyAuthExpirationOptions {
    pub api_version: i32,
}

#[repr(C)]
pub struct EosConnectAuthExpirationCallbackInfo {
    pub client_data: *mut c_void,
    pub local_user_id: EosProductUserId,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct EosP2PSocketId {
    pub api_version: i32,
    pub socket_name: [c_char; EOS_P2P_SOCKETID_SOCKETNAME_SIZE],
}

impl EosP2PSocketId {
    pub fn from_name(name: &str) -> Self {
        let mut socket_name = [0 as c_char; EOS_P2P_SOCKETID_SOCKETNAME_SIZE];
        let bytes = name.as_bytes();
        let copy_len = bytes.len().min(EOS_P2P_SOCKETID_SOCKETNAME_SIZE - 1);
        for (i, &b) in bytes[..copy_len].iter().enumerate() {
            socket_name[i] = b as c_char;
        }
        Self {
            api_version: EOS_P2P_SOCKETID_API_LATEST,
            socket_name,
        }
    }

    pub fn to_string_lossy(&self) -> String {
        unsafe { CStr::from_ptr(self.socket_name.as_ptr()) }
            .to_string_lossy()
            .into_owned()
    }
}

#[repr(C)]
pub struct EosP2PSendPacketOptions {
    pub api_version: i32,
    pub local_user_id: EosProductUserId,
    pub remote_user_id: EosProductUserId,
    pub socket_id: *const EosP2PSocketId,
    pub channel: u8,
    pub data_length_bytes: u32,
    pub data: *const c_void,
    pub allow_delayed_delivery: i32,
    pub reliability: i32,
    pub disable_auto_accept_connection: i32,
}

#[repr(C)]
pub struct EosP2PGetNextReceivedPacketSizeOptions {
    pub api_version: i32,
    pub local_user_id: EosProductUserId,
    pub requested_channel: *const u8,
}

#[repr(C)]
pub struct EosP2PReceivePacketOptions {
    pub api_version: i32,
    pub local_user_id: EosProductUserId,
    pub max_data_size_bytes: u32,
    pub requested_channel: *const u8,
}

#[repr(C)]
pub struct EosP2PAddNotifyPeerConnectionRequestOptions {
    pub api_version: i32,
    pub local_user_id: EosProductUserId,
    pub socket_id: *const EosP2PSocketId,
}

#[repr(C)]
pub struct EosP2POnIncomingConnectionRequestInfo {
    pub client_data: *mut c_void,
    pub local_user_id: EosProductUserId,
    pub remote_user_id: EosProductUserId,
    pub socket_id: *const EosP2PSocketId,
}

#[repr(C)]
pub struct EosP2PAddNotifyPeerConnectionEstablishedOptions {
    pub api_version: i32,
    pub local_user_id: EosProductUserId,
    pub socket_id: *const EosP2PSocketId,
}

#[repr(C)]
pub struct EosP2POnPeerConnectionEstablishedInfo {
    pub client_data: *mut c_void,
    pub local_user_id: EosProductUserId,
    pub remote_user_id: EosProductUserId,
    pub socket_id: *const EosP2PSocketId,
    pub connection_type: i32,
    pub network_type: i32,
}

#[repr(C)]
pub struct EosP2PAddNotifyPeerConnectionInterruptedOptions {
    pub api_version: i32,
    pub local_user_id: EosProductUserId,
    pub socket_id: *const EosP2PSocketId,
}

#[repr(C)]
pub struct EosP2POnPeerConnectionInterruptedInfo {
    pub client_data: *mut c_void,
    pub local_user_id: EosProductUserId,
    pub remote_user_id: EosProductUserId,
    pub socket_id: *const EosP2PSocketId,
}

#[repr(C)]
pub struct EosP2PAddNotifyPeerConnectionClosedOptions {
    pub api_version: i32,
    pub local_user_id: EosProductUserId,
    pub socket_id: *const EosP2PSocketId,
}

#[repr(C)]
pub struct EosP2POnRemoteConnectionClosedInfo {
    pub client_data: *mut c_void,
    pub local_user_id: EosProductUserId,
    pub remote_user_id: EosProductUserId,
    pub socket_id: *const EosP2PSocketId,
    pub reason: i32,
}

#[repr(C)]
pub struct EosP2PAcceptConnectionOptions {
    pub api_version: i32,
    pub local_user_id: EosProductUserId,
    pub remote_user_id: EosProductUserId,
    pub socket_id: *const EosP2PSocketId,
}

#[repr(C)]
pub struct EosP2PCloseConnectionOptions {
    pub api_version: i32,
    pub local_user_id: EosProductUserId,
    pub remote_user_id: EosProductUserId,
    pub socket_id: *const EosP2PSocketId,
}

#[repr(C)]
pub struct EosP2PCloseConnectionsOptions {
    pub api_version: i32,
    pub local_user_id: EosProductUserId,
    pub socket_id: *const EosP2PSocketId,
}

#[repr(C)]
pub struct EosP2PSetRelayControlOptions {
    pub api_version: i32,
    pub relay_control: i32,
}

#[repr(C)]
pub struct EosP2PSetPacketQueueSizeOptions {
    pub api_version: i32,
    pub incoming_packet_queue_max_size_bytes: u64,
    pub outgoing_packet_queue_max_size_bytes: u64,
}

#[repr(C)]
pub struct EosP2PGetPacketQueueInfoOptions {
    pub api_version: i32,
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
pub struct EosP2PPacketQueueInfo {
    pub incoming_packet_queue_max_size_bytes: u64,
    pub incoming_packet_queue_current_size_bytes: u64,
    pub incoming_packet_queue_current_packet_count: u64,
    pub outgoing_packet_queue_max_size_bytes: u64,
    pub outgoing_packet_queue_current_size_bytes: u64,
    pub outgoing_packet_queue_current_packet_count: u64,
}

#[repr(C)]
pub struct EosP2PAddNotifyIncomingPacketQueueFullOptions {
    pub api_version: i32,
}

#[repr(C)]
pub struct EosP2POnIncomingPacketQueueFullInfo {
    pub client_data: *mut c_void,
    pub packet_queue_max_size_bytes: u64,
    pub packet_queue_current_size_bytes: u64,
    pub overflow_packet_local_user_id: EosProductUserId,
    pub overflow_packet_channel: u8,
    pub overflow_packet_size_bytes: u32,
}

#[repr(C)]
pub struct EosSessionsCreateSessionModificationOptions {
    pub api_version: i32,
    pub session_name: *const c_char,
    pub bucket_id: *const c_char,
    pub max_players: u32,
    pub local_user_id: EosProductUserId,
    pub presence_enabled: i32,
    pub session_id: *const c_char,
    pub sanctions_enabled: i32,
    pub allowed_platform_ids: *const u32,
    pub allowed_platform_ids_count: u32,
}

#[repr(C)]
pub struct EosSessionsUpdateSessionModificationOptions {
    pub api_version: i32,
    pub session_name: *const c_char,
}

#[repr(C)]
pub struct EosSessionsUpdateSessionOptions {
    pub api_version: i32,
    pub session_modification_handle: EosHSessionModification,
}

#[repr(C)]
pub struct EosSessionsUpdateSessionCallbackInfo {
    pub result_code: i32,
    pub client_data: *mut c_void,
    pub session_name: *const c_char,
    pub session_id: *const c_char,
}

#[repr(C)]
pub struct EosSessionsDestroySessionOptions {
    pub api_version: i32,
    pub session_name: *const c_char,
}

#[repr(C)]
pub struct EosSessionsDestroySessionCallbackInfo {
    pub result_code: i32,
    pub client_data: *mut c_void,
}

#[repr(C)]
pub struct EosSessionsCreateSessionSearchOptions {
    pub api_version: i32,
    pub max_search_results: u32,
}

#[repr(C)]
pub struct EosSessionModificationSetHostAddressOptions {
    pub api_version: i32,
    pub host_address: *const c_char,
}

#[repr(C)]
pub struct EosSessionModificationSetPermissionLevelOptions {
    pub api_version: i32,
    pub permission_level: i32,
}

#[repr(C)]
pub struct EosSessionModificationSetJoinInProgressAllowedOptions {
    pub api_version: i32,
    pub allow_join_in_progress: i32,
}

#[repr(C)]
pub struct EosSessionModificationSetInvitesAllowedOptions {
    pub api_version: i32,
    pub invites_allowed: i32,
}

#[repr(C)]
pub struct EosSessionModificationSetMaxPlayersOptions {
    pub api_version: i32,
    pub max_players: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub union EosSessionAttributeValue {
    pub as_int64: i64,
    pub as_double: f64,
    pub as_bool: i32,
    pub as_utf8: *const c_char,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct EosSessionsAttributeData {
    pub api_version: i32,
    pub key: *const c_char,
    pub value: EosSessionAttributeValue,
    pub value_type: i32,
}

#[repr(C)]
pub struct EosSessionModificationAddAttributeOptions {
    pub api_version: i32,
    pub session_attribute: *const EosSessionsAttributeData,
    pub advertisement_type: i32,
}

#[repr(C)]
pub struct EosSessionSearchSetMaxResultsOptions {
    pub api_version: i32,
    pub max_search_results: u32,
}

#[repr(C)]
pub struct EosSessionSearchSetParameterOptions {
    pub api_version: i32,
    pub parameter: *const EosSessionsAttributeData,
    pub comparison_op: i32,
}

#[repr(C)]
pub struct EosSessionSearchFindOptions {
    pub api_version: i32,
    pub local_user_id: EosProductUserId,
}

#[repr(C)]
pub struct EosSessionSearchFindCallbackInfo {
    pub result_code: i32,
    pub client_data: *mut c_void,
}

#[repr(C)]
pub struct EosSessionSearchGetSearchResultCountOptions {
    pub api_version: i32,
}

#[repr(C)]
pub struct EosSessionSearchCopySearchResultByIndexOptions {
    pub api_version: i32,
    pub session_index: u32,
}

#[repr(C)]
pub struct EosSessionDetailsCopyInfoOptions {
    pub api_version: i32,
}

#[repr(C)]
pub struct EosSessionDetailsSettings {
    pub api_version: i32,
    pub bucket_id: *const c_char,
    pub num_public_connections: u32,
    pub allow_join_in_progress: i32,
    pub permission_level: i32,
    pub invites_allowed: i32,
    pub sanctions_enabled: i32,
    pub allowed_platform_ids: *const u32,
    pub allowed_platform_ids_count: u32,
}

#[repr(C)]
pub struct EosSessionDetailsInfo {
    pub api_version: i32,
    pub session_id: *const c_char,
    pub host_address: *const c_char,
    pub num_open_public_connections: u32,
    pub settings: *const EosSessionDetailsSettings,
    pub owner_user_id: EosProductUserId,
    pub owner_server_client_id: *const c_char,
}

#[repr(C)]
pub struct EosSessionDetailsCopySessionAttributeByKeyOptions {
    pub api_version: i32,
    pub attr_key: *const c_char,
}

#[repr(C)]
pub struct EosSessionDetailsAttribute {
    pub api_version: i32,
    pub data: *mut EosSessionsAttributeData,
    pub advertisement_type: i32,
}

pub type FnGetVersion = unsafe extern "system" fn() -> *const c_char;
pub type FnEResultToString = unsafe extern "system" fn(i32) -> *const c_char;
pub type FnInitialize = unsafe extern "system" fn(*const EosInitializeOptions) -> i32;
pub type FnShutdown = unsafe extern "system" fn() -> i32;
pub type FnPlatformCreate = unsafe extern "system" fn(*const EosPlatformOptions) -> EosHPlatform;
pub type FnPlatformRelease = unsafe extern "system" fn(EosHPlatform);
pub type FnPlatformTick = unsafe extern "system" fn(EosHPlatform);
pub type FnPlatformGetConnectInterface = unsafe extern "system" fn(EosHPlatform) -> EosHConnect;
pub type FnPlatformGetSessionsInterface = unsafe extern "system" fn(EosHPlatform) -> EosHSessions;
pub type FnPlatformGetP2PInterface = unsafe extern "system" fn(EosHPlatform) -> EosHP2P;
pub type FnLoggingSetCallback = unsafe extern "system" fn(Option<EosLogMessageFunc>) -> i32;

pub type FnProductUserIdIsValid = unsafe extern "system" fn(EosProductUserId) -> i32;
pub type FnProductUserIdToString =
    unsafe extern "system" fn(EosProductUserId, *mut c_char, *mut i32) -> i32;
pub type FnProductUserIdFromString = unsafe extern "system" fn(*const c_char) -> EosProductUserId;

pub type FnConnectOnCreateDeviceIdCallback =
    unsafe extern "system" fn(*const EosConnectCreateDeviceIdCallbackInfo);
pub type FnConnectOnLoginCallback = unsafe extern "system" fn(*const EosConnectLoginCallbackInfo);
pub type FnConnectOnCreateUserCallback =
    unsafe extern "system" fn(*const EosConnectCreateUserCallbackInfo);
pub type FnConnectOnAuthExpirationCallback =
    unsafe extern "system" fn(*const EosConnectAuthExpirationCallbackInfo);

pub type FnConnectCreateDeviceId = unsafe extern "system" fn(
    EosHConnect,
    *const EosConnectCreateDeviceIdOptions,
    *mut c_void,
    FnConnectOnCreateDeviceIdCallback,
);
pub type FnConnectLogin = unsafe extern "system" fn(
    EosHConnect,
    *const EosConnectLoginOptions,
    *mut c_void,
    FnConnectOnLoginCallback,
);
pub type FnConnectCreateUser = unsafe extern "system" fn(
    EosHConnect,
    *const EosConnectCreateUserOptions,
    *mut c_void,
    FnConnectOnCreateUserCallback,
);
pub type FnConnectAddNotifyAuthExpiration = unsafe extern "system" fn(
    EosHConnect,
    *const EosConnectAddNotifyAuthExpirationOptions,
    *mut c_void,
    FnConnectOnAuthExpirationCallback,
) -> EosNotificationId;
pub type FnConnectRemoveNotifyAuthExpiration =
    unsafe extern "system" fn(EosHConnect, EosNotificationId);

pub type FnP2POnIncomingConnectionRequestCallback =
    unsafe extern "system" fn(*const EosP2POnIncomingConnectionRequestInfo);
pub type FnP2POnPeerConnectionEstablishedCallback =
    unsafe extern "system" fn(*const EosP2POnPeerConnectionEstablishedInfo);
pub type FnP2POnPeerConnectionInterruptedCallback =
    unsafe extern "system" fn(*const EosP2POnPeerConnectionInterruptedInfo);
pub type FnP2POnRemoteConnectionClosedCallback =
    unsafe extern "system" fn(*const EosP2POnRemoteConnectionClosedInfo);
pub type FnP2POnIncomingPacketQueueFullCallback =
    unsafe extern "system" fn(*const EosP2POnIncomingPacketQueueFullInfo);

pub type FnP2PSendPacket =
    unsafe extern "system" fn(EosHP2P, *const EosP2PSendPacketOptions) -> i32;
pub type FnP2PGetNextReceivedPacketSize = unsafe extern "system" fn(
    EosHP2P,
    *const EosP2PGetNextReceivedPacketSizeOptions,
    *mut u32,
) -> i32;
pub type FnP2PReceivePacket = unsafe extern "system" fn(
    EosHP2P,
    *const EosP2PReceivePacketOptions,
    *mut EosProductUserId,
    *mut EosP2PSocketId,
    *mut u8,
    *mut c_void,
    *mut u32,
) -> i32;
pub type FnP2PAddNotifyPeerConnectionRequest = unsafe extern "system" fn(
    EosHP2P,
    *const EosP2PAddNotifyPeerConnectionRequestOptions,
    *mut c_void,
    FnP2POnIncomingConnectionRequestCallback,
) -> EosNotificationId;
pub type FnP2PRemoveNotifyPeerConnectionRequest =
    unsafe extern "system" fn(EosHP2P, EosNotificationId);
pub type FnP2PAddNotifyPeerConnectionEstablished = unsafe extern "system" fn(
    EosHP2P,
    *const EosP2PAddNotifyPeerConnectionEstablishedOptions,
    *mut c_void,
    FnP2POnPeerConnectionEstablishedCallback,
) -> EosNotificationId;
pub type FnP2PRemoveNotifyPeerConnectionEstablished =
    unsafe extern "system" fn(EosHP2P, EosNotificationId);
pub type FnP2PAddNotifyPeerConnectionInterrupted = unsafe extern "system" fn(
    EosHP2P,
    *const EosP2PAddNotifyPeerConnectionInterruptedOptions,
    *mut c_void,
    FnP2POnPeerConnectionInterruptedCallback,
) -> EosNotificationId;
pub type FnP2PRemoveNotifyPeerConnectionInterrupted =
    unsafe extern "system" fn(EosHP2P, EosNotificationId);
pub type FnP2PAddNotifyPeerConnectionClosed = unsafe extern "system" fn(
    EosHP2P,
    *const EosP2PAddNotifyPeerConnectionClosedOptions,
    *mut c_void,
    FnP2POnRemoteConnectionClosedCallback,
) -> EosNotificationId;
pub type FnP2PRemoveNotifyPeerConnectionClosed =
    unsafe extern "system" fn(EosHP2P, EosNotificationId);
pub type FnP2PAddNotifyIncomingPacketQueueFull = unsafe extern "system" fn(
    EosHP2P,
    *const EosP2PAddNotifyIncomingPacketQueueFullOptions,
    *mut c_void,
    FnP2POnIncomingPacketQueueFullCallback,
) -> EosNotificationId;
pub type FnP2PRemoveNotifyIncomingPacketQueueFull =
    unsafe extern "system" fn(EosHP2P, EosNotificationId);
pub type FnP2PAcceptConnection =
    unsafe extern "system" fn(EosHP2P, *const EosP2PAcceptConnectionOptions) -> i32;
pub type FnP2PCloseConnection =
    unsafe extern "system" fn(EosHP2P, *const EosP2PCloseConnectionOptions) -> i32;
pub type FnP2PCloseConnections =
    unsafe extern "system" fn(EosHP2P, *const EosP2PCloseConnectionsOptions) -> i32;
pub type FnP2PSetRelayControl =
    unsafe extern "system" fn(EosHP2P, *const EosP2PSetRelayControlOptions) -> i32;
pub type FnP2PSetPacketQueueSize =
    unsafe extern "system" fn(EosHP2P, *const EosP2PSetPacketQueueSizeOptions) -> i32;
pub type FnP2PGetPacketQueueInfo = unsafe extern "system" fn(
    EosHP2P,
    *const EosP2PGetPacketQueueInfoOptions,
    *mut EosP2PPacketQueueInfo,
) -> i32;

pub type FnSessionsOnUpdateSessionCallback =
    unsafe extern "system" fn(*const EosSessionsUpdateSessionCallbackInfo);
pub type FnSessionsOnDestroySessionCallback =
    unsafe extern "system" fn(*const EosSessionsDestroySessionCallbackInfo);
pub type FnSessionSearchOnFindCallback =
    unsafe extern "system" fn(*const EosSessionSearchFindCallbackInfo);

pub type FnSessionsCreateSessionModification = unsafe extern "system" fn(
    EosHSessions,
    *const EosSessionsCreateSessionModificationOptions,
    *mut EosHSessionModification,
) -> i32;
pub type FnSessionsUpdateSessionModification = unsafe extern "system" fn(
    EosHSessions,
    *const EosSessionsUpdateSessionModificationOptions,
    *mut EosHSessionModification,
) -> i32;
pub type FnSessionsUpdateSession = unsafe extern "system" fn(
    EosHSessions,
    *const EosSessionsUpdateSessionOptions,
    *mut c_void,
    FnSessionsOnUpdateSessionCallback,
);
pub type FnSessionsDestroySession = unsafe extern "system" fn(
    EosHSessions,
    *const EosSessionsDestroySessionOptions,
    *mut c_void,
    FnSessionsOnDestroySessionCallback,
);
pub type FnSessionsCreateSessionSearch = unsafe extern "system" fn(
    EosHSessions,
    *const EosSessionsCreateSessionSearchOptions,
    *mut EosHSessionSearch,
) -> i32;
pub type FnSessionModificationRelease = unsafe extern "system" fn(EosHSessionModification);
pub type FnSessionModificationSetHostAddress = unsafe extern "system" fn(
    EosHSessionModification,
    *const EosSessionModificationSetHostAddressOptions,
) -> i32;
pub type FnSessionModificationSetPermissionLevel = unsafe extern "system" fn(
    EosHSessionModification,
    *const EosSessionModificationSetPermissionLevelOptions,
) -> i32;
pub type FnSessionModificationSetJoinInProgressAllowed = unsafe extern "system" fn(
    EosHSessionModification,
    *const EosSessionModificationSetJoinInProgressAllowedOptions,
) -> i32;
pub type FnSessionModificationSetInvitesAllowed = unsafe extern "system" fn(
    EosHSessionModification,
    *const EosSessionModificationSetInvitesAllowedOptions,
) -> i32;
pub type FnSessionModificationSetMaxPlayers = unsafe extern "system" fn(
    EosHSessionModification,
    *const EosSessionModificationSetMaxPlayersOptions,
) -> i32;
pub type FnSessionModificationAddAttribute = unsafe extern "system" fn(
    EosHSessionModification,
    *const EosSessionModificationAddAttributeOptions,
) -> i32;
pub type FnSessionSearchRelease = unsafe extern "system" fn(EosHSessionSearch);
pub type FnSessionSearchSetMaxResults =
    unsafe extern "system" fn(EosHSessionSearch, *const EosSessionSearchSetMaxResultsOptions) -> i32;
pub type FnSessionSearchSetParameter =
    unsafe extern "system" fn(EosHSessionSearch, *const EosSessionSearchSetParameterOptions) -> i32;
pub type FnSessionSearchFind = unsafe extern "system" fn(
    EosHSessionSearch,
    *const EosSessionSearchFindOptions,
    *mut c_void,
    FnSessionSearchOnFindCallback,
);
pub type FnSessionSearchGetSearchResultCount = unsafe extern "system" fn(
    EosHSessionSearch,
    *const EosSessionSearchGetSearchResultCountOptions,
) -> u32;
pub type FnSessionSearchCopySearchResultByIndex = unsafe extern "system" fn(
    EosHSessionSearch,
    *const EosSessionSearchCopySearchResultByIndexOptions,
    *mut EosHSessionDetails,
) -> i32;
pub type FnSessionDetailsRelease = unsafe extern "system" fn(EosHSessionDetails);
pub type FnSessionDetailsCopyInfo = unsafe extern "system" fn(
    EosHSessionDetails,
    *const EosSessionDetailsCopyInfoOptions,
    *mut *mut EosSessionDetailsInfo,
) -> i32;
pub type FnSessionDetailsInfoRelease = unsafe extern "system" fn(*mut EosSessionDetailsInfo);
pub type FnSessionDetailsCopySessionAttributeByKey = unsafe extern "system" fn(
    EosHSessionDetails,
    *const EosSessionDetailsCopySessionAttributeByKeyOptions,
    *mut *mut EosSessionDetailsAttribute,
) -> i32;
pub type FnSessionDetailsAttributeRelease =
    unsafe extern "system" fn(*mut EosSessionDetailsAttribute);

pub struct EosApi {
    pub get_version: FnGetVersion,
    pub result_to_string: FnEResultToString,
    pub initialize: FnInitialize,
    pub shutdown: FnShutdown,
    pub platform_create: FnPlatformCreate,
    pub platform_release: FnPlatformRelease,
    pub platform_tick: FnPlatformTick,
    pub platform_get_connect_interface: FnPlatformGetConnectInterface,
    pub platform_get_sessions_interface: FnPlatformGetSessionsInterface,
    pub platform_get_p2p_interface: FnPlatformGetP2PInterface,
    pub logging_set_callback: FnLoggingSetCallback,

    pub puid_is_valid: FnProductUserIdIsValid,
    pub puid_to_string: FnProductUserIdToString,
    pub puid_from_string: FnProductUserIdFromString,

    pub connect_create_device_id: FnConnectCreateDeviceId,
    pub connect_login: FnConnectLogin,
    pub connect_create_user: FnConnectCreateUser,
    pub connect_add_notify_auth_expiration: FnConnectAddNotifyAuthExpiration,
    pub connect_remove_notify_auth_expiration: FnConnectRemoveNotifyAuthExpiration,

    pub p2p_send_packet: FnP2PSendPacket,
    pub p2p_get_next_received_packet_size: FnP2PGetNextReceivedPacketSize,
    pub p2p_receive_packet: FnP2PReceivePacket,
    pub p2p_add_notify_peer_connection_request: FnP2PAddNotifyPeerConnectionRequest,
    pub p2p_remove_notify_peer_connection_request: FnP2PRemoveNotifyPeerConnectionRequest,
    pub p2p_add_notify_peer_connection_established: FnP2PAddNotifyPeerConnectionEstablished,
    pub p2p_remove_notify_peer_connection_established: FnP2PRemoveNotifyPeerConnectionEstablished,
    pub p2p_add_notify_peer_connection_interrupted: FnP2PAddNotifyPeerConnectionInterrupted,
    pub p2p_remove_notify_peer_connection_interrupted: FnP2PRemoveNotifyPeerConnectionInterrupted,
    pub p2p_add_notify_peer_connection_closed: FnP2PAddNotifyPeerConnectionClosed,
    pub p2p_remove_notify_peer_connection_closed: FnP2PRemoveNotifyPeerConnectionClosed,
    pub p2p_add_notify_incoming_packet_queue_full: FnP2PAddNotifyIncomingPacketQueueFull,
    pub p2p_remove_notify_incoming_packet_queue_full: FnP2PRemoveNotifyIncomingPacketQueueFull,
    pub p2p_accept_connection: FnP2PAcceptConnection,
    pub p2p_close_connection: FnP2PCloseConnection,
    pub p2p_close_connections: FnP2PCloseConnections,
    pub p2p_set_relay_control: FnP2PSetRelayControl,
    pub p2p_set_packet_queue_size: FnP2PSetPacketQueueSize,
    pub p2p_get_packet_queue_info: Option<FnP2PGetPacketQueueInfo>,

    pub sessions_create_session_modification: FnSessionsCreateSessionModification,
    pub sessions_update_session_modification: FnSessionsUpdateSessionModification,
    pub sessions_update_session: FnSessionsUpdateSession,
    pub sessions_destroy_session: FnSessionsDestroySession,
    pub sessions_create_session_search: FnSessionsCreateSessionSearch,
    pub session_modification_release: FnSessionModificationRelease,
    pub session_modification_set_host_address: FnSessionModificationSetHostAddress,
    pub session_modification_set_permission_level: FnSessionModificationSetPermissionLevel,
    pub session_modification_set_join_in_progress_allowed:
        FnSessionModificationSetJoinInProgressAllowed,
    pub session_modification_set_invites_allowed: FnSessionModificationSetInvitesAllowed,
    pub session_modification_set_max_players: FnSessionModificationSetMaxPlayers,
    pub session_modification_add_attribute: FnSessionModificationAddAttribute,
    pub session_search_release: FnSessionSearchRelease,
    pub session_search_set_max_results: FnSessionSearchSetMaxResults,
    pub session_search_set_parameter: FnSessionSearchSetParameter,
    pub session_search_find: FnSessionSearchFind,
    pub session_search_get_search_result_count: FnSessionSearchGetSearchResultCount,
    pub session_search_copy_search_result_by_index: FnSessionSearchCopySearchResultByIndex,
    pub session_details_release: FnSessionDetailsRelease,
    pub session_details_copy_info: FnSessionDetailsCopyInfo,
    pub session_details_info_release: FnSessionDetailsInfoRelease,
    pub session_details_copy_session_attribute_by_key: FnSessionDetailsCopySessionAttributeByKey,
    pub session_details_attribute_release: FnSessionDetailsAttributeRelease,

    // Библиотека должна выгружаться самой последней после всех указателей
    _lib: Library,
}

impl EosApi {
    pub fn dll_filename() -> &'static str {
        #[cfg(target_os = "windows")]
        {
            "EOSSDK-Win64-Shipping.dll"
        }
        #[cfg(target_os = "linux")]
        {
            "libEOSSDK-Linux-Shipping.so"
        }
        #[cfg(target_os = "macos")]
        {
            "libEOSSDK-Mac-Shipping.dylib"
        }
    }

    pub fn candidate_library_paths() -> Vec<PathBuf> {
        let name = Self::dll_filename();
        let os_dir = if cfg!(target_os = "windows") {
            "windows"
        } else if cfg!(target_os = "linux") {
            "linux"
        } else {
            "macos"
        };
        let mut paths = Vec::new();
        let mut push_unique = |p: PathBuf| {
            if !paths.contains(&p) {
                paths.push(p);
            }
        };
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                push_unique(dir.join(name));
            }
        }
        if let Ok(cwd) = std::env::current_dir() {
            push_unique(cwd.join(name));
            push_unique(cwd.join("third_party/eos").join(os_dir).join(name));
            push_unique(cwd.join("third_party/eos").join(name));
        }
        push_unique(PathBuf::from(".").join(name));
        push_unique(PathBuf::from("third_party/eos").join(os_dir).join(name));
        push_unique(PathBuf::from("third_party/eos").join(name));
        push_unique(PathBuf::from(name));
        push_unique(PathBuf::from("SDK/Bin").join(name));
        paths
    }

    pub fn load() -> Result<Self, String> {
        let mut last_err = String::new();
        let mut lib_opt = None;
        for p in Self::candidate_library_paths() {
            if p.exists() {
                match unsafe { Library::new(&p) } {
                    Ok(lib) => {
                        lib_opt = Some(lib);
                        break;
                    }
                    Err(e) => {
                        last_err = format!("{}: {}", p.display(), e);
                    }
                }
            }
        }
        if lib_opt.is_none() {
            match extract_embedded_sdk_to_cache() {
                Ok(Some(cached_path)) => match unsafe { Library::new(&cached_path) } {
                    Ok(lib) => lib_opt = Some(lib),
                    Err(e) => {
                        last_err = format!("{}: {}", cached_path.display(), e);
                    }
                },
                Ok(None) => {}
                Err(e) => {
                    if last_err.is_empty() {
                        last_err = e;
                    }
                }
            }
        }
        if lib_opt.is_none() {
            match unsafe { Library::new(Self::dll_filename()) } {
                Ok(lib) => lib_opt = Some(lib),
                Err(e) => {
                    if last_err.is_empty() {
                        last_err = e.to_string();
                    }
                }
            }
        }

        let lib = lib_opt.ok_or_else(|| {
            format!(
                "{} not found ({})",
                Self::dll_filename(),
                if last_err.is_empty() { "missing" } else { &last_err }
            )
        })?;

        unsafe fn sym<T: Copy>(lib: &Library, name: &[u8]) -> Result<T, String> {
            unsafe {
                lib.get::<T>(name)
                    .map(|s| *s)
                    .map_err(|e| format!("Missing EOS symbol {}: {}", String::from_utf8_lossy(name), e))
            }
        }

        unsafe {
            Ok(Self {
                get_version: sym(&lib, b"EOS_GetVersion\0")?,
                result_to_string: sym(&lib, b"EOS_EResult_ToString\0")?,
                initialize: sym(&lib, b"EOS_Initialize\0")?,
                shutdown: sym(&lib, b"EOS_Shutdown\0")?,
                platform_create: sym(&lib, b"EOS_Platform_Create\0")?,
                platform_release: sym(&lib, b"EOS_Platform_Release\0")?,
                platform_tick: sym(&lib, b"EOS_Platform_Tick\0")?,
                platform_get_connect_interface: sym(&lib, b"EOS_Platform_GetConnectInterface\0")?,
                platform_get_sessions_interface: sym(&lib, b"EOS_Platform_GetSessionsInterface\0")?,
                platform_get_p2p_interface: sym(&lib, b"EOS_Platform_GetP2PInterface\0")?,
                logging_set_callback: sym(&lib, b"EOS_Logging_SetCallback\0")?,

                puid_is_valid: sym(&lib, b"EOS_ProductUserId_IsValid\0")?,
                puid_to_string: sym(&lib, b"EOS_ProductUserId_ToString\0")?,
                puid_from_string: sym(&lib, b"EOS_ProductUserId_FromString\0")?,

                connect_create_device_id: sym(&lib, b"EOS_Connect_CreateDeviceId\0")?,
                connect_login: sym(&lib, b"EOS_Connect_Login\0")?,
                connect_create_user: sym(&lib, b"EOS_Connect_CreateUser\0")?,
                connect_add_notify_auth_expiration: sym(
                    &lib,
                    b"EOS_Connect_AddNotifyAuthExpiration\0",
                )?,
                connect_remove_notify_auth_expiration: sym(
                    &lib,
                    b"EOS_Connect_RemoveNotifyAuthExpiration\0",
                )?,

                p2p_send_packet: sym(&lib, b"EOS_P2P_SendPacket\0")?,
                p2p_get_next_received_packet_size: sym(&lib, b"EOS_P2P_GetNextReceivedPacketSize\0")?,
                p2p_receive_packet: sym(&lib, b"EOS_P2P_ReceivePacket\0")?,
                p2p_add_notify_peer_connection_request: sym(
                    &lib,
                    b"EOS_P2P_AddNotifyPeerConnectionRequest\0",
                )?,
                p2p_remove_notify_peer_connection_request: sym(
                    &lib,
                    b"EOS_P2P_RemoveNotifyPeerConnectionRequest\0",
                )?,
                p2p_add_notify_peer_connection_established: sym(
                    &lib,
                    b"EOS_P2P_AddNotifyPeerConnectionEstablished\0",
                )?,
                p2p_remove_notify_peer_connection_established: sym(
                    &lib,
                    b"EOS_P2P_RemoveNotifyPeerConnectionEstablished\0",
                )?,
                p2p_add_notify_peer_connection_interrupted: sym(
                    &lib,
                    b"EOS_P2P_AddNotifyPeerConnectionInterrupted\0",
                )?,
                p2p_remove_notify_peer_connection_interrupted: sym(
                    &lib,
                    b"EOS_P2P_RemoveNotifyPeerConnectionInterrupted\0",
                )?,
                p2p_add_notify_peer_connection_closed: sym(
                    &lib,
                    b"EOS_P2P_AddNotifyPeerConnectionClosed\0",
                )?,
                p2p_remove_notify_peer_connection_closed: sym(
                    &lib,
                    b"EOS_P2P_RemoveNotifyPeerConnectionClosed\0",
                )?,
                p2p_add_notify_incoming_packet_queue_full: sym(
                    &lib,
                    b"EOS_P2P_AddNotifyIncomingPacketQueueFull\0",
                )?,
                p2p_remove_notify_incoming_packet_queue_full: sym(
                    &lib,
                    b"EOS_P2P_RemoveNotifyIncomingPacketQueueFull\0",
                )?,
                p2p_accept_connection: sym(&lib, b"EOS_P2P_AcceptConnection\0")?,
                p2p_close_connection: sym(&lib, b"EOS_P2P_CloseConnection\0")?,
                p2p_close_connections: sym(&lib, b"EOS_P2P_CloseConnections\0")?,
                p2p_set_relay_control: sym(&lib, b"EOS_P2P_SetRelayControl\0")?,
                p2p_set_packet_queue_size: sym(&lib, b"EOS_P2P_SetPacketQueueSize\0")?,
                p2p_get_packet_queue_info: lib
                    .get::<FnP2PGetPacketQueueInfo>(b"EOS_P2P_GetPacketQueueInfo\0")
                    .ok()
                    .map(|s| *s),

                sessions_create_session_modification: sym(
                    &lib,
                    b"EOS_Sessions_CreateSessionModification\0",
                )?,
                sessions_update_session_modification: sym(
                    &lib,
                    b"EOS_Sessions_UpdateSessionModification\0",
                )?,
                sessions_update_session: sym(&lib, b"EOS_Sessions_UpdateSession\0")?,
                sessions_destroy_session: sym(&lib, b"EOS_Sessions_DestroySession\0")?,
                sessions_create_session_search: sym(&lib, b"EOS_Sessions_CreateSessionSearch\0")?,
                session_modification_release: sym(&lib, b"EOS_SessionModification_Release\0")?,
                session_modification_set_host_address: sym(
                    &lib,
                    b"EOS_SessionModification_SetHostAddress\0",
                )?,
                session_modification_set_permission_level: sym(
                    &lib,
                    b"EOS_SessionModification_SetPermissionLevel\0",
                )?,
                session_modification_set_join_in_progress_allowed: sym(
                    &lib,
                    b"EOS_SessionModification_SetJoinInProgressAllowed\0",
                )?,
                session_modification_set_invites_allowed: sym(
                    &lib,
                    b"EOS_SessionModification_SetInvitesAllowed\0",
                )?,
                session_modification_set_max_players: sym(
                    &lib,
                    b"EOS_SessionModification_SetMaxPlayers\0",
                )?,
                session_modification_add_attribute: sym(
                    &lib,
                    b"EOS_SessionModification_AddAttribute\0",
                )?,
                session_search_release: sym(&lib, b"EOS_SessionSearch_Release\0")?,
                session_search_set_max_results: sym(&lib, b"EOS_SessionSearch_SetMaxResults\0")?,
                session_search_set_parameter: sym(&lib, b"EOS_SessionSearch_SetParameter\0")?,
                session_search_find: sym(&lib, b"EOS_SessionSearch_Find\0")?,
                session_search_get_search_result_count: sym(
                    &lib,
                    b"EOS_SessionSearch_GetSearchResultCount\0",
                )?,
                session_search_copy_search_result_by_index: sym(
                    &lib,
                    b"EOS_SessionSearch_CopySearchResultByIndex\0",
                )?,
                session_details_release: sym(&lib, b"EOS_SessionDetails_Release\0")?,
                session_details_copy_info: sym(&lib, b"EOS_SessionDetails_CopyInfo\0")?,
                session_details_info_release: sym(&lib, b"EOS_SessionDetails_Info_Release\0")?,
                session_details_copy_session_attribute_by_key: sym(
                    &lib,
                    b"EOS_SessionDetails_CopySessionAttributeByKey\0",
                )?,
                session_details_attribute_release: sym(
                    &lib,
                    b"EOS_SessionDetails_Attribute_Release\0",
                )?,

                _lib: lib,
            })
        }
    }

    pub fn result_str(&self, code: i32) -> String {
        unsafe {
            let p = (self.result_to_string)(code);
            if p.is_null() {
                format!("EOS_Error({})", code)
            } else {
                CStr::from_ptr(p).to_string_lossy().into_owned()
            }
        }
    }

    pub fn puid_to_string_opt(&self, puid: EosProductUserId) -> Option<String> {
        if puid.is_null() {
            return None;
        }
        unsafe {
            if (self.puid_is_valid)(puid) != EOS_TRUE {
                return None;
            }
            let mut buf = [0 as c_char; 64];
            let mut len = buf.len() as i32;
            let rc = (self.puid_to_string)(puid, buf.as_mut_ptr(), &mut len);
            if rc != EOS_RESULT_SUCCESS {
                return None;
            }
            Some(CStr::from_ptr(buf.as_ptr()).to_string_lossy().into_owned())
        }
    }

    pub fn puid_from_str(&self, s: &str) -> EosProductUserId {
        let Ok(cs) = CString::new(s.trim()) else {
            return std::ptr::null_mut();
        };
        unsafe { (self.puid_from_string)(cs.as_ptr()) }
    }
}

static EMBEDDED_EOS_SDK: OnceLock<(&'static [u8], &'static str)> = OnceLock::new();

#[cfg(not(test))]
pub fn register_embedded_eos_sdk(bytes: &'static [u8], tag: &'static str) {
    if !bytes.is_empty() {
        let _ = EMBEDDED_EOS_SDK.set((bytes, tag));
    }
}

fn sanitize_cache_tag(tag: &str) -> String {
    let clean: String = tag
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    if clean.is_empty() {
        "default".to_string()
    } else {
        clean
    }
}

fn embedded_sdk_cache_dirs(tag: &str) -> Vec<PathBuf> {
    let folder = sanitize_cache_tag(tag);
    let mut dirs = Vec::new();
    #[cfg(target_os = "windows")]
    {
        if let Some(local) = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
            dirs.push(PathBuf::from(local).join("Anterio").join("eos_sdk").join(&folder));
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        if let Some(xdg) = std::env::var_os("XDG_CACHE_HOME").filter(|v| !v.is_empty()) {
            dirs.push(PathBuf::from(xdg).join("anterio").join("eos_sdk").join(&folder));
        } else if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
            dirs.push(
                PathBuf::from(home)
                    .join(".cache")
                    .join("anterio")
                    .join("eos_sdk")
                    .join(&folder),
            );
        }
    }
    let fallback = std::env::temp_dir().join("anterio_eos_sdk").join(&folder);
    if !dirs.contains(&fallback) {
        dirs.push(fallback);
    }
    dirs
}

fn unpack_sdk_bytes_to_dir(dir: &Path, filename: &str, bytes: &[u8]) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dir)
        .map_err(|e| format!("Failed to create EOS cache dir {}: {}", dir.display(), e))?;

    let target_path = dir.join(filename);
    if let Ok(meta) = std::fs::metadata(&target_path) {
        if meta.is_file() && meta.len() == bytes.len() as u64 {
            return Ok(target_path);
        }
    }

    let tmp_name = format!(
        ".{}.tmp.{}.{:?}",
        filename,
        std::process::id(),
        std::thread::current().id()
    );
    let tmp_path = dir.join(tmp_name);
    std::fs::write(&tmp_path, bytes)
        .map_err(|e| format!("Failed to write embedded EOS SDK {}: {}", tmp_path.display(), e))?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp_path, std::fs::Permissions::from_mode(0o755));
    }

    if let Err(rename_err) = std::fs::rename(&tmp_path, &target_path) {
        if std::fs::metadata(&target_path)
            .map(|m| m.is_file() && m.len() == bytes.len() as u64)
            .unwrap_or(false)
        {
            let _ = std::fs::remove_file(&tmp_path);
            return Ok(target_path);
        }
        let _ = std::fs::remove_file(&tmp_path);
        return Err(format!(
            "Failed to finalize EOS SDK at {}: {}",
            target_path.display(),
            rename_err
        ));
    }

    Ok(target_path)
}

fn extract_embedded_sdk_to_cache() -> Result<Option<PathBuf>, String> {
    let Some(&(bytes, tag)) = EMBEDDED_EOS_SDK.get() else {
        return Ok(None);
    };
    if bytes.is_empty() {
        return Ok(None);
    }

    let filename = EosApi::dll_filename();
    let mut last_err = String::new();
    for dir in embedded_sdk_cache_dirs(tag) {
        match unpack_sdk_bytes_to_dir(&dir, filename, bytes) {
            Ok(p) => return Ok(Some(p)),
            Err(e) => last_err = e,
        }
    }
    Err(last_err)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_eos_p2p_packet_queue_info_abi_layout() {
        assert_eq!(std::mem::size_of::<EosP2PPacketQueueInfo>(), 48);
        assert_eq!(
            std::mem::offset_of!(EosP2PPacketQueueInfo, incoming_packet_queue_max_size_bytes),
            0
        );
        assert_eq!(
            std::mem::offset_of!(EosP2PPacketQueueInfo, incoming_packet_queue_current_size_bytes),
            8
        );
        assert_eq!(
            std::mem::offset_of!(EosP2PPacketQueueInfo, incoming_packet_queue_current_packet_count),
            16
        );
        assert_eq!(
            std::mem::offset_of!(EosP2PPacketQueueInfo, outgoing_packet_queue_max_size_bytes),
            24
        );
        assert_eq!(
            std::mem::offset_of!(EosP2PPacketQueueInfo, outgoing_packet_queue_current_size_bytes),
            32
        );
        assert_eq!(
            std::mem::offset_of!(EosP2PPacketQueueInfo, outgoing_packet_queue_current_packet_count),
            40
        );
    }

    #[test]
    fn test_candidate_paths_include_cwd_dot_and_unpack_sdk() {
        let paths = EosApi::candidate_library_paths();
        let name = EosApi::dll_filename();
        assert!(paths.contains(&PathBuf::from(".").join(name)));
        assert!(paths.iter().any(|p| p.ends_with(name) && p != &PathBuf::from(name)));

        let tmp_dir = std::env::temp_dir().join(format!(
            "anterio_eos_unpack_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        let payload = b"EOS_MOCK_SDK_PAYLOAD_123456";
        let out1 = unpack_sdk_bytes_to_dir(&tmp_dir, name, payload).unwrap();
        assert_eq!(std::fs::read(&out1).unwrap(), payload);

        // Повторный вызов на уже существующем файле корректно возвращает тот же путь
        let out2 = unpack_sdk_bytes_to_dir(&tmp_dir, name, payload).unwrap();
        assert_eq!(out1, out2);

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }
}