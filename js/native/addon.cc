#include <node_api.h>
#include <vectoripc/vipc.h>
#include <atomic>
#include <cmath>
#include <cstring>
#include <memory>
#include <mutex>
#include <stdexcept>
#include <string>
#include <thread>
#include <vector>

namespace {
constexpr uint32_t MaxTimeout = 30000;
constexpr size_t MaxJobs = 32, MaxBytes = 64u * 1024 * 1024;
constexpr size_t MaxReaderJobs = 24, MaxReaderBytes = 48u * 1024 * 1024;
std::mutex budget_lock;
size_t active_jobs = 0, active_bytes = 0, reader_jobs = 0, reader_bytes = 0;
const napi_type_tag handle_tag{0xa9183806fbbd8611ULL,0xb281fd9dc5dd1cc7ULL};

void check(napi_status s) { if (s != napi_ok) throw std::runtime_error("Node-API call failed"); }
napi_value undef(napi_env e) { napi_value v; check(napi_get_undefined(e,&v)); return v; }
napi_value num(napi_env e, uint32_t n) { napi_value v; check(napi_create_uint32(e,n,&v)); return v; }
napi_value boolean(napi_env e, bool b) { napi_value v; check(napi_get_boolean(e,b,&v)); return v; }
napi_value str(napi_env e, const char* s) { napi_value v; check(napi_create_string_utf8(e,s,NAPI_AUTO_LENGTH,&v)); return v; }
void set(napi_env e,napi_value o,const char* k,napi_value v) { check(napi_set_named_property(e,o,k,v)); }
napi_value get(napi_env e,napi_value o,const char* k) { napi_value v; check(napi_get_named_property(e,o,k,&v)); return v; }
uint32_t u32(napi_env e,napi_value v,uint32_t max) {
    double n; check(napi_get_value_double(e,v,&n));
    if (!std::isfinite(n)||n<0||n>max||std::floor(n)!=n) throw std::range_error("invalid unsigned integer");
    return static_cast<uint32_t>(n);
}
std::string endpoint(napi_env e,napi_value v) {
    size_t n; check(napi_get_value_string_utf8(e,v,nullptr,0,&n));
    if (!n||n>VIPC_ENDPOINT_MAX) throw std::range_error("invalid endpoint");
    char buf[VIPC_ENDPOINT_MAX+1]; size_t copied;
    check(napi_get_value_string_utf8(e,v,buf,sizeof(buf),&copied));
    if (copied!=n||std::strlen(buf)!=n||!vipc_endpoint_is_valid(buf)) throw std::range_error("invalid endpoint");
    return std::string(buf,n);
}
struct Handle {
    vipc_server* server=nullptr;
    vipc_channel* channel=nullptr;
    std::atomic<bool> reader{false}, writer{false};
    ~Handle() { if(channel) vipc_channel_destroy(channel); if(server) vipc_server_destroy(server); }
};
using Ref=std::shared_ptr<Handle>;
void finalize_handle(napi_env,void* data,void*) { delete static_cast<Ref*>(data); }
napi_value wrap(napi_env e,const Ref& h) {
    napi_value obj; check(napi_create_object(e,&obj)); check(napi_type_tag_object(e,obj,&handle_tag));
    auto p=std::make_unique<Ref>(h);
    check(napi_wrap(e,obj,p.get(),finalize_handle,nullptr,nullptr)); p.release(); return obj;
}
Ref* unwrap(napi_env e,napi_value v) {
    bool ok=false; check(napi_check_object_type_tag(e,v,&handle_tag,&ok));
    if(!ok) throw std::invalid_argument("invalid native handle");
    void* p=nullptr; check(napi_unwrap(e,v,&p)); if(!p) throw std::invalid_argument("invalid handle");
    return static_cast<Ref*>(p);
}
enum Op:uint32_t { Listen, Connect, Accept, Wait, Send, Receive };
struct Job {
    Op op=Listen;
    Ref handle, result;
    std::atomic<bool>* slot=nullptr;
    std::string name;
    uint32_t timeout=0, count=0;
    vipc_message message{};
    vipc_error error{};
    vipc_status status=VIPC_OK;
    std::vector<uint8_t> bytes;
    napi_deferred deferred=nullptr;
    napi_threadsafe_function tsfn=nullptr;
    std::thread worker;
    bool reserved=false;
    bool reader_budget=false;
    size_t charged=0;
    void reserve(size_t n) {
        std::lock_guard<std::mutex> lock(budget_lock);
        reader_budget=op==Accept||op==Wait||op==Receive;
        if(active_jobs>=MaxJobs||n>MaxBytes-active_bytes||
           (reader_budget&&(reader_jobs>=MaxReaderJobs||n>MaxReaderBytes-reader_bytes)))
            throw std::runtime_error("VectorIPC operation budget exhausted");
        ++active_jobs; active_bytes+=n; charged=n; reserved=true;
        if(reader_budget) { ++reader_jobs; reader_bytes+=n; }
    }
    void unlock_slot() { if(slot) { slot->store(false); slot=nullptr; } }
    void release_budget() {
        std::vector<uint8_t>().swap(bytes);
        if(reserved) {
            std::lock_guard<std::mutex> lock(budget_lock);
            --active_jobs; active_bytes-=charged;
            if(reader_budget) { --reader_jobs; reader_bytes-=charged; }
            reserved=false;
        }
    }
    ~Job() {
        if(worker.joinable()) worker.join();
        unlock_slot();
        release_budget();
    }
    void run() noexcept {
        switch(op) {
            case Listen: status=vipc_server_create(name.c_str(),&result->server,&error); break;
            case Connect: status=vipc_client_connect(name.c_str(),timeout,&result->channel,&error); break;
            case Accept: status=vipc_server_accept(handle->server,timeout,&result->channel,&error); break;
            case Wait: status=vipc_channel_wait_readable(handle->channel,timeout,&error); break;
            case Send: status=vipc_channel_send(handle->channel,&message,bytes.data(),timeout,&error); break;
            case Receive: status=vipc_channel_receive(handle->channel,&message,bytes.data(),static_cast<uint32_t>(bytes.size()),&count,timeout,&error); break;
        }
        // The slot and native handle remain owned until completion is delivered.
        auto f=tsfn;
        if(napi_call_threadsafe_function(f,nullptr,napi_tsfn_nonblocking)!=napi_closing)
            napi_release_threadsafe_function(f,napi_tsfn_release);
    }
};
void finalize_job(napi_env,void* data,void*) { delete static_cast<Job*>(data); }
napi_value err(napi_env e,const char* text) {
    napi_value out; check(napi_create_error(e,nullptr,str(e,text),&out)); return out;
}
void complete(napi_env e,napi_value,void* context,void*) {
    auto& j=*static_cast<Job*>(context);
    if(!e) return;
    if(j.worker.joinable()) j.worker.join();
    j.unlock_slot();
    j.handle.reset();
    try {
        if(j.status!=VIPC_OK && !(j.op==Wait&&j.status==VIPC_ERR_TIMEOUT)) {
            auto error=err(e,vipc_status_name(j.status));
            set(e,error,"name",str(e,"TransportError")); set(e,error,"status",num(e,j.status));
            set(e,error,"phase",num(e,j.error.phase)); set(e,error,"platformCode",num(e,j.error.platform_code));
            set(e,error,"required",num(e,j.status==VIPC_ERR_BUFFER_TOO_SMALL?j.message.payload_size:0));
            j.release_budget();
            check(napi_reject_deferred(e,j.deferred,error)); return;
        }
        napi_value value=undef(e);
        if(j.op<=Accept) value=wrap(e,j.result);
        else if(j.op==Wait) value=boolean(e,j.status==VIPC_OK);
        else if(j.op==Receive) {
            if(j.count>j.bytes.size()) throw std::runtime_error("native receive count exceeds capacity");
            check(napi_create_object(e,&value));
            auto m=undef(e); check(napi_create_object(e,&m));
            set(e,m,"kind",num(e,j.message.kind)); set(e,m,"flags",num(e,j.message.flags));
            set(e,m,"operation",num(e,j.message.operation));
            napi_value id; check(napi_create_bigint_uint64(e,j.message.correlation_id,&id)); set(e,m,"correlationId",id);
            napi_value buf; check(napi_create_buffer_copy(e,j.count,j.bytes.data(),nullptr,&buf));
            set(e,value,"message",m); set(e,value,"payload",buf);
        }
        j.release_budget();
        check(napi_resolve_deferred(e,j.deferred,value));
    } catch(const std::exception& ex) {
        j.release_budget();
        napi_value message, error;
        if(napi_create_string_utf8(e,ex.what(),NAPI_AUTO_LENGTH,&message)==napi_ok &&
           napi_create_error(e,nullptr,message,&error)==napi_ok) napi_reject_deferred(e,j.deferred,error);
    }
}
napi_value submit(napi_env e,napi_callback_info info) {
    try {
        size_t argc=6; napi_value a[6]; check(napi_get_cb_info(e,info,&argc,a,nullptr,nullptr));
        if(argc!=6) throw std::invalid_argument("invalid submit arguments");
        auto j=std::make_unique<Job>(); j->op=static_cast<Op>(u32(e,a[0],Receive));
        j->timeout=u32(e,a[3],MaxTimeout);
        if(j->op<=Accept) j->result=std::make_shared<Handle>();
        if(j->op==Listen||j->op==Connect) j->name=endpoint(e,a[2]);
        else {
            j->handle=*unwrap(e,a[1]);
            if(!j->handle||(j->op==Accept?!j->handle->server:!j->handle->channel)) throw std::invalid_argument("closed or wrong handle");
            auto& slot=j->op==Send?j->handle->writer:j->handle->reader;
            bool expected=false;
            if(!slot.compare_exchange_strong(expected,true)) throw std::runtime_error("VectorIPC operation already active in this direction");
            j->slot=&slot;
        }
        if(j->op==Send) {
            j->message.kind=u32(e,get(e,a[4],"kind"),5);
            j->message.flags=u32(e,get(e,a[4],"flags"),1);
            j->message.operation=u32(e,get(e,a[4],"operation"),UINT32_MAX);
            bool exact; check(napi_get_value_bigint_uint64(e,get(e,a[4],"correlationId"),&j->message.correlation_id,&exact));
            if(!exact) throw std::range_error("invalid correlationId");
            bool isbuf; check(napi_is_buffer(e,a[5],&isbuf)); if(!isbuf) throw std::invalid_argument("payload must be Buffer");
            void* p; size_t n; check(napi_get_buffer_info(e,a[5],&p,&n));
            if(n>VIPC_MAX_PAYLOAD_BYTES) throw std::range_error("payload too large");
            j->message.payload_size=static_cast<uint32_t>(n);
            if(vipc_protocol_validate(&j->message)!=VIPC_PROTOCOL_OK) throw std::invalid_argument("invalid message");
            j->reserve(n); if(n) { auto* b=static_cast<uint8_t*>(p); j->bytes.assign(b,b+n); }
        } else if(j->op==Receive) { size_t n=u32(e,a[5],VIPC_MAX_PAYLOAD_BYTES); j->reserve(n); j->bytes.resize(n); }
        else j->reserve(0);
        napi_value promise; check(napi_create_promise(e,&j->deferred,&promise));
        check(napi_create_threadsafe_function(e,nullptr,nullptr,str(e,"VectorIPC"),1,1,j.get(),finalize_job,j.get(),complete,&j->tsfn));
        auto* raw=j.release();
        try { raw->worker=std::thread([raw]{raw->run();}); }
        catch(...) {
            auto f=raw->tsfn;
            napi_reject_deferred(e,raw->deferred,err(e,"unable to start VectorIPC worker"));
            napi_release_threadsafe_function(f,napi_tsfn_release);
        }
        return promise;
    } catch(const std::exception& ex) { napi_throw_error(e,nullptr,ex.what()); return nullptr; }
}
napi_value close(napi_env e,napi_callback_info info) {
    try { size_t n=1; napi_value a; check(napi_get_cb_info(e,info,&n,&a,nullptr,nullptr)); if(n!=1) throw std::invalid_argument("missing handle"); unwrap(e,a)->reset(); return undef(e); }
    catch(const std::exception& ex){napi_throw_error(e,nullptr,ex.what());return nullptr;}
}
napi_value metadata(napi_env e,napi_callback_info info) {
    try {
        size_t n=1; napi_value a; check(napi_get_cb_info(e,info,&n,&a,nullptr,nullptr));
        if(n!=1) throw std::invalid_argument("missing handle");
        auto h=*unwrap(e,a); if(!h||!h->channel) throw std::invalid_argument("closed channel");
        napi_value o; check(napi_create_object(e,&o)); set(e,o,"isOpen",boolean(e,vipc_channel_is_open(h->channel)!=0));
        set(e,o,"peerPid",num(e,vipc_channel_peer_pid(h->channel))); set(e,o,"peerSessionId",num(e,vipc_channel_peer_session_id(h->channel))); return o;
    } catch(const std::exception& ex){napi_throw_error(e,nullptr,ex.what());return nullptr;}
}
napi_value init(napi_env e,napi_value exports) {
    try {
        if(vipc_abi_version()!=1) throw std::runtime_error("VectorIPC ABI mismatch");
        napi_property_descriptor p[]={{"submit",nullptr,submit,nullptr,nullptr,nullptr,napi_default,nullptr},{"close",nullptr,close,nullptr,nullptr,nullptr,napi_default,nullptr},{"metadata",nullptr,metadata,nullptr,nullptr,nullptr,napi_default,nullptr}};
        check(napi_define_properties(e,exports,3,p)); return exports;
    } catch(const std::exception& ex){napi_throw_error(e,nullptr,ex.what());return nullptr;}
}
}
NAPI_MODULE(NODE_GYP_MODULE_NAME,init)
