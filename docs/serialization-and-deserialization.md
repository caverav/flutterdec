## Summary

An analysis of Dart's internal serialization/deserialization mechanism performed at compile time when generating standalone executables or modular _snapshots_, that contain the information an embedded or separate Dart runtime requires to recreate a memory heap from which it will run and extract runtime information of compile-time constant objects. This will serve as the continuation of my [first issue](https://github.com/caverav/flutterdec/issues/23) where I describe the boostrapping flow for a Flutter application on the Android platform.

## Context

It isn't mandatory to read the first part in order to understand the topic covered here, but you might want to do it to get a grasp of the bigger picture and the architecture and inter-operation of the multiple processes involved in the runtime of a Flutter application. So, to make a clarification on the scope of both parts: the first part covered what was mostly Android-side embedder code covered. Here, I'll cover the native (C++) side of the framework, delving into the Dart virtual-machine internals.

* The `// [...]` comments mean that some parts of the function or code block were omitted, as to not lose focus on the more important lines. 
* I'll try to link the source file where the definition of a class is the first time I mention it, I might forget to do this.
* I'll be re-reading these notes, adding more details and going in-depth about certain aspects of the flow that are potentially important, so the version you are reading now is probably not final (2026-02-28).
* If I miss anything or you have proposed corrections or improvements to the clarity of the writing, please feel free to let me know.
* Code blocks annotated with `sdk` are from the Dart SDK itself. Assume that it is from the Flutter codebase otherwise.

## Part 1 - Initialization of the  Dart virtual machine

In the previous part, I described the Flutter's bootstrapping code from the Android platform code perspective, i.e mostly only the Java-side of the implementation: the embedder. I also mentioned an interesting function whose explanation I omitted, as it is a native function I wanted to save for this part, as it deserved a description separately. I'm talking about the `AttachJNI` function, and what it does. If you read the first part, you might recall that this function is first invoked from Java, from the `FlutterEngine` constructor, right after the `startInitizalization` and `ensureInitializationComplete` functions. Take a moment to read the description of `FlutterEngine`'s constructor behavior towards the end of the first issue so you have a clear notion of where inside the bootstrapping flow this occur. 

The course the fact that this function is called only after the aforementioned initialization functions is no coincidence: those two functions are in charge of loading and initializing the native-side code (`libflutter.so`), the binary where the native-side of the Flutter engine and the `AttachJNI` functions are defined.

`FlutterEngine.java`

```java
    if (!flutterJNI.isAttached()) {
      attachToJni();
    }
```

```java
  private void attachToJni() {
    // [...]
    flutterJNI.attachToNative();
    // [...]
  }
```

`FlutterJNI.java`

```java
  @UiThread
  public void attachToNative() {
    // [...]
      nativeShellHolderId = performNativeAttach(this);
    // [...]
  }
  @VisibleForTesting
  public long performNativeAttach(@NonNull FlutterJNI flutterJNI) {
    return nativeAttach(flutterJNI);
  }

  private native long nativeAttach(@NonNull FlutterJNI flutterJNI);
```

The `nativeAttach` function is implemented in C++, as the `AttachJNI` function:

`platform_view_android_jni_impl.cc`

```c++
static jlong AttachJNI(JNIEnv* env, jclass clazz, jobject flutterJNI) {
  fml::jni::JavaObjectWeakGlobalRef java_object(env, flutterJNI);
  std::shared_ptr<PlatformViewAndroidJNI> jni_facade =
      std::make_shared<PlatformViewAndroidJNIImpl>(java_object);
  auto shell_holder = std::make_unique<AndroidShellHolder>(
      FlutterMain::Get().GetSettings(), jni_facade,
      FlutterMain::Get().GetAndroidRenderingAPI()); // 1
  if (shell_holder->IsValid()) {
    return reinterpret_cast<jlong>(shell_holder.release());
  } else {
    return 0;
  }
}
```

An `AndroidShellHolder` instance is created as a singleton smart pointer (through the `make_unique` call). A value of `0` is returned back to Java if the operation isn't successful. Notice the call to `FlutterMain::Get().GetSettings()`. You might remember from the first part that a `FlutterMain` singleton was created by the `Init` function. The `settings` argument to the `AndroidShellHolder` constructor is thus nothing more than the option flags passed by `ensureInitializationComplete` to `Init`, which used to create `FlutterMain` singleton.

Let us now see the constructor call for the `AndroidShellHolder` class, which is where the rest of the initialization flow continues:

`android_shell_holder.cc`

```c++
AndroidShellHolder::AndroidShellHolder(
    const flutter::Settings& settings,
    std::shared_ptr<PlatformViewAndroidJNI> jni_facade,
    AndroidRenderingAPI android_rendering_api)
    : settings_(settings),
      jni_facade_(jni_facade),
      android_rendering_api_(android_rendering_api) {

  // [...]

  host_config.io_config = fml::Thread::ThreadConfig(
      flutter::ThreadHost::ThreadHostConfig::MakeThreadName(
          flutter::ThreadHost::Type::kIo, thread_label),
      fml::Thread::ThreadPriority::kNormal); // 1

  thread_host_ = std::make_shared<ThreadHost>(host_config); // 2

  // [...]

  flutter::TaskRunners task_runners(thread_label,     // label
                                    platform_runner,  // platform
                                    raster_runner,    // raster
                                    ui_runner,        // ui
                                    io_runner         // io
  ); // 3

  shell_ =
      Shell::Create(GetDefaultPlatformData(),  // window data
                    task_runners,              // task runners
                    settings_,                 // settings
                    on_create_platform_view,   // platform view create callback
                    on_create_rasterizer       // rasterizer create callback
      ); // 4

	// [...]
}
```

This function does a couple thing but the most important of them is the creation of the `shell_` instance, which is the instance providing the interface with which Flutter interacts with the Dart runtime. With the call to `Shell::Create`, we finally abandon Flutter's platform-specific (Android, in our case) code, and finally enter native platform-independent implementations and behavior. Before addressing the `Shell::Create` function, let us break down briefly what this function does:

1. Three thread names are created, these names will identify the threads used by the `AndroidShellHolder` and the native side to perform different tasks and separate responsibilities. These threads are the `raster`, `ui` and `io` threads. There's one more thread, the one in charge of receiving and sending messages to the platform code, the `platform` thread, you might notice that only three names are being created, though. The reason for this is that the very thread where this constructor is being called IS the `platform` thread. Which is also as you might have guessed, the very same thread our Android platform spawned to run our Java code, and corresponds to an Android `Looper` object.

2. A `ThreadHost` object is called. This object is used to manage and represent the group of four threads used by the Flutter engine.

3. A `TaskRunners` object is created with references to four `TaskRunner` objects, one of each of the threads. These runners will be in charge of executing asynchronous tasks on the thread they are "attached" to.

4. Finally, a `Shell` object is created. This is a singleton of course, and it is, as mentioned, the interface the native code will use to interact with the Dart runtime. We will analyze the function that returns this object `Shell::Create` next.

Something worth mentioning is that there might not be a `ui` thread at all. Depending on the platform where the Flutter engine is being run, both the `platform` and `ui` thread are one and the same, with a single "merged" thread dealing with both responsibilities.

The call to `Shell::Create` is very significative, as this is the place where the Dart virtual machine will be launched and given context of what binaries it should load, which *isolates* it will have to run and where are they located (the ELF symbols used to identify them inside `libapp.so`), and prepare the runtime for the execution of the Dart entry-point, which is the exact moment where our Flutter application finally receives control of execution, and it can be said that our Flutter app is finally executing (have in mind that thus far, all code is bootstrapping code). Let us take a look at the function:

`shell.cc`

```c++
std::unique_ptr<Shell> Shell::Create(
    ...
    Settings settings,
    ...) {
  
  // [...]
  
  auto [vm, isolate_snapshot] = InferVmInitDataFromSettings(settings);

  return CreateWithSnapshot(platform_data,                     //
                            task_runners,                      //
                            /*parent_thread_merger=*/nullptr,  //
                            /*parent_io_manager=*/nullptr,     //
                            resource_cache_limit_calculator,   //
                            settings,                          //
                            std::move(vm),                     //
                            std::move(isolate_snapshot),       //
                            on_create_platform_view,           //
                            on_create_rasterizer,              //
                            CreateEngine, is_gpu_disabled); 
}
```

The body of this function is small, and its execution forks into two different function calls to `InferVmInitDataFromSettings` and to `CreateWithSnapshot`, with the latter being the one that returns the `Shell` object. We'll take a look at both of them in order:

`shell.cc`

```c++
std::pair<DartVMRef, fml::RefPtr<const DartSnapshot>>
Shell::InferVmInitDataFromSettings(Settings& settings) {

  auto vm_snapshot = DartSnapshot::VMSnapshotFromSettings(settings); // 1
  auto isolate_snapshot = DartSnapshot::IsolateSnapshotFromSettings(settings);// 1
  
  auto vm = DartVMRef::Create(settings, vm_snapshot, isolate_snapshot); // 2

  if (!isolate_snapshot) {
    isolate_snapshot = vm->GetVMData()->GetIsolateSnapshot(); // 3
  }
  return {std::move(vm), isolate_snapshot}; // 4
}
```

The first part of the function call is `InferVmInitDataFromSettings`, which returns a `DartVMRef` and a `DartSnapshot` instance wrapped by a `RefPtr`. The `DartVMRef` object contains a reference to a `DartVM` instance, which is not a Dart SDK type just yet, but rather a class that serves as a representation of a running instance of a virtual machine, and whose `DartVM::Create` method is a wrapper for Dart's `Dart_Initialize`, the actual function pertaining to the Dart embedding library that performs the initialization of the virtual machine. There should only be a single instance of `DartVM` throughout the entire execution of the application.

You might notice by reading the definition of `DartVM` that there does not seem to be a reference to an internal Dart type representing the running virtual machine instance, and you would be correct by noticing this: the communication channels that enable bidirectional communication from platform code to Dart are some specialized Dart API's IPC functions such as `Dart_Invoke`, `Dart_PostCObject` or `Dart_PostInteger`.

In short, the `InferVmInitDataFromSettings` does the following:

1. Fetches the virtual machine isolate snapshot. This isolate is always present in a Dart execution environment, and contains information that's used mostly used by the runtime, such as fundamental objects and types. The *isolate snapshot* is more or less a misnomer, and it refers to the application-specific snapshot. It contains both data and instructions from the user Dart code. This will be our target when reversing a Flutter application. I said it was a misnomer because it suggests that the `vm_snapshot` is not an isolate. It technically is just a "container for VM-global objects", but it is called the **vm isolate** inside Dart's source. Keep it in mind if you see further references to "VM isolate" in these notes: it exclusively means the "isolate" spawned from the contents of the VM data snapshot as basis.

2. A `DartVMRef` object is constructed and initialized, and a reference to it is returned in to the `vm` local. If there was already a running virtual machine instance prior to this point, the reference to it is returned instead. The `DartVMRef` object contains a strong reference to a `DartVM` singleton, the native-side representation of a currently running Dart virtual machine, of which there should only be one, in the context of a Flutter application execution. 

 3. The previously existing virtual machine's isolate snapshot is used if an `isolate_snapshot` argument isn't provided.

4. Both a `DartVMRef` and the isolate snapshot are returned. The isolates are of type `DartIsolate`.

Ultimately, this function will end up calling the `Dart_Initialize` function, which, according to Dart's documentation: "*Initializes the VM.*" Yeah, that's it. Well, the function itself is not well documented, but this is due to the fact that the documentation is "elsewhere". One might not get a detailed description of what the function does and what each of the steps do, but it is possible to get a general idea of what it does from the `params` parameter that this function receives:

`sdk/dart_api.h`

```c++
DART_EXPORT DART_API_WARN_UNUSED_RESULT char* Dart_Initialize(
    Dart_InitializeParams* params);
```

And here's the definition for the `Dart_InitializeParams` struct (omitting fields that are not relevant in our scope):

`sdk/dart_api.h`

```c++
typedef struct {
  // [...]
  const uint8_t* vm_snapshot_data; // 1
  const uint8_t* vm_snapshot_instructions; // 1
  
  Dart_IsolateGroupCreateCallback create_group; // 2
  Dart_InitializeIsolateCallback initialize_isolate; // 2
  Dart_IsolateShutdownCallback shutdown_isolate; // 2
  Dart_IsolateCleanupCallback cleanup_isolate; // 2
  Dart_IsolateGroupCleanupCallback cleanup_group; // 2

  Dart_ThreadStartCallback thread_start; // 3
  Dart_ThreadExitCallback thread_exit; // 3
  Dart_FileOpenCallback file_open; // 3
  Dart_FileReadCallback file_read; // 3
  Dart_FileWriteCallback file_write; // 3
  Dart_FileCloseCallback file_close; // 3
  // [...]
} Dart_InitializeParams;
```

1.  The virtual machine snapshot data and instructions.
2.  Isolate-related callbacks, for when an isolate is created, initialized, shutdown, cleaned, and for when a group of isolates is cleaned, respectively.
3. Callbacks for input/output and thread operations performed by the current isolate.

### Part 2 - Finding the entrypoint and transfering control to it

Now, all of that will initialize the text and data segments of the VM isolate, create an isolate resource group, and finally create and initialize the VM isolate using the former supplies. But this is *just* the **VM** isolate, which doesn't contain user code or data, at all. The thing is, at this point, no user code or data has been loaded yet. Dart (our code) is yet to be transferred execution control. This leads us to our next milestone: how does Flutter load the "main" or "user" isolate, finds the entry-point in it and transfers control to it? Let us see:

`FlutterEngineGroup.java`

```java
engine.getDartExecutor().executeDartEntrypoint(dartEntrypoint, dartEntrypointArgs);
```

Right after the `FlutterEngine` constructor returns, that function is called. Towards the end of past issue, I made an imprecision: I mentioned that this function was called at some point after entering `onStart`, but this isn't at all true. It **is** true that `executeDartEntrypoint` is called there, but that's only a **fallback**, in case the call right above wasn't able to transfer control to Dart. Now, this might happen if the entry-point isn't the default `main`, but one defined by a custom intent, in which case the invocation might be after `onStart`. Now, what does this `executeDartEntrypoint` do? Its native implementation is defined as follows:

`platform_view_android_jni_impl.cc`

```c++
static void RunBundleAndSnapshotFromLibrary(...)
{
  // [...]
  ANDROID_SHELL_HOLDER->Launch(std::move(apk_asset_provider), entrypoint,
                               libraryUrl, entrypoint_args, engineId);
}
```

The interesting part here is `ANDROID_SHELL_HOLDER`. What is it? Recall that in the first issue, we covered the `FlutterJNI`'s `attachToNative` function. That function creates an `AndroidShellHolder` instance and returns a pointer to it to the Java code that invokes it, as a `jlong`. The `shell_holder` parameter you see below is nothing more than that very same pointer, and the `ANDROID_SHELL_HOLDER` macro is:

```c++
#define ANDROID_SHELL_HOLDER (reinterpret_cast<AndroidShellHolder*>(shell_holder))
```

In summary, a casting of that `jlong` into a pointer type, whose `Launch` method gets invoked. This function receives the entry-point name, the `libraryUrl` parameter, the arguments for the entry-point and an `engineId` (there can be multiple `FlutterEngine` instances).

`android_shell_holder.cc`

```c++
void AndroidShellHolder::Launch(...)
{
  // [...]
  
  auto config = BuildRunConfiguration(entrypoint, libraryUrl, entrypoint_args);
  // [...]
  shell_->RunEngine(std::move(config.value()));
}
```

Now, the shell instance's `RunEngine` (the `shell_` field set in the `AttachJNI` function) method will be called:

`shell.cc`

```c++
void Shell::RunEngine(
    RunConfiguration run_configuration,
    const std::function<void(Engine::RunStatus)>& result_callback) {
  // [...]
  fml::TaskRunner::RunNowOrPostTask(
      task_runners_.GetUITaskRunner(),
      fml::MakeCopyable(
          [run_configuration = std::move(run_configuration),
           weak_engine = weak_engine_, result]() mutable {
            // [...]
            auto run_result = weak_engine->Run(std::move(run_configuration));
            // [...]
          }));
}
```

The `weak_engine` variable, a reference to `weak_engine_` has its `Run` method called. This task is not performed in the main thread (`platform`) where we are right now, but it is posted to the `ui` thread instead, which is the one in charge of continuing and completing this flow.

You are wondering what `weak_engine_` is. It's a weak pointer to an `Engine` instance. In addition, you might have noticed that I didn't cover the `CreateWithSnapshot` function. I didn't deem it necessary, as it doesn't perform any crucial enough task so that could be described within the scope of this research. The important thing you need to know is that the `Engine` instance I mentioned is created inside that function. Now, let us move into `Engine::Run`, which gets passed a `RunConfiguration` object, which is a wrapper for the arguments, entry-point name and the library URI. This function will run the so-called "root" isolate, which is the isolate containing both the user data and user instructions, let us see:

`engine.cc`

```c++
Engine::RunStatus Engine::Run(RunConfiguration configuration) {
  // [...]

  if (runtime_controller_->IsRootIsolateRunning()) {
    return RunStatus::FailureAlreadyRunning;
  }

  if (!runtime_controller_->LaunchRootIsolate(
          settings_,                                 //
          root_isolate_create_callback,              //
          configuration.GetEntrypoint(),             //
          configuration.GetEntrypointLibrary(),      //
          configuration.GetEntrypointArgs(),         //
          configuration.TakeIsolateConfiguration(),  //
          native_assets_manager_,                    //
          configuration.GetEngineId()))              //
  {
    return RunStatus::Failure;
  }
  
  // [...]
  return Engine::RunStatus::Success;
}
```

This flow is deep as you can see, but we are nearing its end on the Flutter side, after which I'll start describing the underlying Dart SDK that ultimately gets called, so bear with me. This function will first check whether the isolate isn't running first, and if not, it will launch it through `LaunchRootIsolate`, which we will omit given that this function is pretty much a wrapper for the method `DartIsolate::CreateRunningRootIsolate`:

`dart_isolate.cc`

```c++
std::weak_ptr<DartIsolate> DartIsolate::CreateRunningRootIsolate(...) {
  
  // [...]

  auto isolate = CreateRootIsolate(settings,                           //
                                   isolate_snapshot,                   //
                                   std::move(platform_configuration),  //
                                   isolate_flags,                      //
                                   isolate_create_callback,            //
                                   isolate_shutdown_callback,          //
                                   context,                            //
                                   spawning_isolate,                   //
                                   std::move(native_assets_manager)    //
                                   )
                     .lock(); // 1
 
  // [...]

  if (!isolate->RunFromLibrary(std::move(dart_entrypoint_library),  //
                               std::move(dart_entrypoint),          //
                               dart_entrypoint_args)) { // 2
    FML_LOG(ERROR) << "Could not run the run main Dart entrypoint.";
    return {};
  }
  
  // [...]
 
  return isolate;
}
```

Now, this function performs multiple tasks that I've snipped, the most important ones are:

1. `CreateRootIsolate` is called. This function declares a lambda function, `isolate_maker`, whose definition varies depending on whether the `spawning_isolate` argument is set. This argument is only set when another existing isolate is creating the current isolate. Given a non-null value for the argument, the isolate is created using the SDK's `Dart_CreateIsolateInGroup`. This is not our case, as this is the first isolate created by the engine, not counting the VM isolate created during the Dart virtual machine startup flow. Consequently, the `isolate_maker` will invoke `Dart_CreateIsolateGroup` instead, which creates a new isolate group with the user isolate as root and first isolate of said group (every isolate must belong to an isolate group, and in fact, there's no "`Dart_CreateIsolate`" function or similar in the Dart API). A `DartIsolate` reference is returned by `CreateRootIsolate`.
 
   The `Dart_CreateIsolateGroup` does **not** transfer control to the Dart entry-point just yet, as this function's responsibilities are to create the isolate's heap, deserialize the data snapshot into it, and return the corresponding `Dart_Isolate` object. Notice: the function does not have to do anything special to the instruction snapshot, as it is a symbol living inside `libapp.so`'s `.text` section, which is mapped to an executable region in memory, thus the precompiled AOT code mapping was already performed by the operating system during ELF augmentation. We will further explore this function when studying the snapshot deserialization process.

2. Finally, the `RunFromLibrary` call follows. And this function does exactly what you think: ends up invoking the now mapped and ready isolate's entry-point, transferring control to it.

This function is right at the edge between Flutter and Dart, in fact, you can see that it calls a few functions prepended with `Dart_`, those are all functions from the Dart SDK. Let us take a look:

`dart_isolate.cc`

```c++
bool DartIsolate::RunFromLibrary(std::optional<std::string> library_name,
                                 std::optional<std::string> entrypoint,
                                 const std::vector<std::string>& args) {

  auto library_handle =
      library_name.has_value() && !library_name.value().empty()
          ? ::Dart_LookupLibrary(tonic::ToDart(library_name.value().c_str()))
          : ::Dart_RootLibrary(); // 1
  auto entrypoint_handle = entrypoint.has_value() && !entrypoint.value().empty()
                               ? tonic::ToDart(entrypoint.value().c_str())
                               : tonic::ToDart("main"); // 2
  

  auto user_entrypoint_function =
      ::Dart_GetField(library_handle, entrypoint_handle); // 3

  auto entrypoint_args = tonic::ToDart(args); // 4

  if (!InvokeMainEntrypoint(user_entrypoint_function, entrypoint_args)) { // 5
    return false;
  }

  phase_ = Phase::Running;

  return true; // 5
}
```

I didn't snip this function at all, so we will review the entirety of it, with special focus on steps 1, 3 and 5, but first, let's disclose an important definition: the `Dart_Handle`. A `Dart_Hanlde` is a Dart API type that essentially acts as a generic pointer (think of it as `void*`) to different kind of types inside the Dart API. It is an opaque type, defined as `typedef struct _Dart_Handle* Dart_Handle;`. The `_Dart_Handle` type is undefined, so the type definition is just a pointer to an incomplete type. As such, it is type-casted to the appropriate internal pointer type before being operated on, by the Dart runtime. This is the job of the Dart function that receives the handle as an argument, and you are never meant to operate on it directly. Now:

1. A `Dart_Handle` to a library object is returned, this object will either be the root library or a custom library (for when the engine is initialized with a custom intent that defines the library URI containing the entry point). In a normal scenario, we won't define any custom library, so the root library will be used instead. The root library is nothing but the code corresponding to the source file used at compile time, when calling the `dart compile` command. In Flutter's case, the `flutter` command line tool will fallback to `lib/main.dart` if nothing is provided using the `--target` option. This handle is thus a pointer to an internal Dart object, a `Library` object, to be more specific.

2. The entry-point handle, which is just a pointer to a string object stored in the isolate's heap, containing the string "main" in our case. This allocation and heap writing is done by `tonic::ToDart("main");`. Functions defined in the `tonic` namespace are a series of specialized template functions that will internally invoke Dart-specific allocation routines, in this case, `ToDart` will resolve to calls `Dart_NewStringFromCString`, as it is being passed a string literal.

3. A handle to the field itself is obtained. `Dart_GetField` receives a pair `(scope, field)`, where scope can be either a library object, a type object or an instance object, in which cases a top-level symbol, a static definition or a instance member handles are returned, respectively. In our case, we get the `main` top-level symbol handle, which after knowing what a handle is, we know it's essentially a pointer to the main function.

4. Arguments are casted to a list type that Dart can understand.

5. The `InvokeMainEntrypoint` is called passing the handles we obtained in the previous steps as arguments.

Naturally, if what we want is to be able to deterministically recover entry point information such as name, library where it is, offset into the instruction snapshot and arguments (if any), we need to perform the exact same steps as this function, therefore, we need to replicate its behavior. Given this, let us finish this second part taking a deeper look into `InvokeMainEntrypoint`, how root library information is recovered from the snapshot (and how Dart gets a handle to it), and finally how Dart uses this information to precisely identify and obtain the handle that uniquely identifies the entry-point:

`sdk/dart.cc`

```c++
ErrorPtr Dart::InitIsolateGroupFromSnapshot(
    Thread* T,
    const uint8_t* snapshot_data,
    const uint8_t* snapshot_instructions,
    const uint8_t* kernel_buffer,
    intptr_t kernel_buffer_size) {
    
	auto IG = T->isolate_group();
	 
	// [...]
    FullSnapshotReader reader(snapshot, snapshot_instructions, T);
    const Error& error = Error::Handle(reader.ReadProgramSnapshot());
    // [...]
}
```

At some point during the initialization of the user isolate group, which started with the call to `Dart_CreateIsolateGroup`, we will arrive to the function above. A function that will receive a `Thread` (object representing the current thread which is being used as execution context to create and initialize this isolate group), and raw pointers to the byte data inside the snapshot data and instruction sections. The complete call stack is `dart_api_impl.cc/Dart_CreateIsolateGroup` -> `dart.cc/InitializeIsolateGroup` ->  `dart.cc/InitIsolateGroupFromSnapshot`.

The `InitIsolateGroupFromSnapshot` will eventually create an `FullSnapshotReader` instance, and invoke its `ReadProgramSnapshot` method, which in turn, will create a `Deserializer` instance, and use it to deserialize the data snapshot into the newly created heap. In the third and final part of this research issue, I'll try to make a thorough description of this function, given it is this research's main topic, but for now, let's focus on a specific part of this process: finding the root library inside the serialized data and setting it as the root library of the current isolate.

The `ReadRoots` function is called during `Deserializer::Deserialize`. This is the place we want to take a look at, to find where exactly we can get a reference to a `Library` object containing the information about the code portion where our entry-point will be at. I'll cover this function, but first, let us define what this `ObjectStore` is. Every time an isolate group is created, an object store is created alongside it. This store is used to hold references to common data shared by all of the isolates belonging to that group, and one such pieces of data is precisely the root library, declared as the `root_library_` private member of the `ObjectSotre` class through a macro. See:

`sdk/object_store.h`

```c++
#define OBJECT_STORE_FIELD_LIST(R_, RW, ARW_RELAXED, ARW_AR, LAZY_CORE,        \
                                LAZY_ASYNC, LAZY_ISOLATE, LAZY_INTERNAL,       \
                                LAZY_FFI)                                      \
  /* */                                                                        \
  // [...]
  RW(Library, root_library)                                                    \
  // [...]
```

The object store defines an **enormous** list of common objects using the `OBJECT_STORE_FIELD_LIST`. This macro receives 9 more macros as a parameter, that will be expanded to a method or member definition inside the `ObjectStore` class, depending on the macro passed as arguments. The field declaration occurs here:

`sdk/object_store.h`

```c++
class ObjectStore 
{
	// [...]
  OBJECT_STORE_FIELD_LIST(DECLARE_OBJECT_STORE_FIELD,
                          DECLARE_OBJECT_STORE_FIELD,
                          DECLARE_ATOMIC_OBJECT_STORE_FIELD,
                          DECLARE_LAZY_OBJECT_STORE_FIELD,
                          DECLARE_LAZY_OBJECT_STORE_FIELD,
                          DECLARE_LAZY_OBJECT_STORE_FIELD,
                          DECLARE_LAZY_OBJECT_STORE_FIELD,
                          DECLARE_LAZY_OBJECT_STORE_FIELD,
                          DECLARE_LAZY_OBJECT_STORE_FIELD)
    // [...]
}
```

So `RW(Library, root_library)` expands to `DECLARE_OBJECT_STORE_FIELD(Library, root_library)` whose definition is:

```c++
#define DECLARE_OBJECT_STORE_FIELD(type, name) type##Ptr name##_;
```

And thus expands to:

```c++
LibraryPtr root_library_;
```

In summary, this is how all the data fields stored inside an `ObjectStore` instance are declared, including the one we care about, `root_library`. At this point, two questions remain to be answered before finishing this second part:

1. How does the `Deserializer` recover the serialized object store data into the in-memory `ObjectStore` from the snapshot?
2.  How, after getting an offset to our serialized root `Library` object, we use the information in it to find the `main` (entry-point) function that it contains?

Let's tackle them in order, first:

`sdk/app_snapshot.cc`

```c++
  void ReadRoots(Deserializer* d) override {
    ObjectPtr* from = object_store_->from();
    ObjectPtr* to = object_store_->to_snapshot(d->kind());
    for (ObjectPtr* p = from; p <= to; p++) {
      *p = d->ReadRef();
    }
    // [...]
  }
```

During the deserialization process, the `ReadRoots` function is called, as I previously mentioned, and this function will (among other things) iterate the whole object store and call `ReadRef` on the `Deserializer`, setting the field to the returned value. At some point `root_library` will be deserialized too. But it is not clear from that code snippet where exactly in the snapshot data does the deserializer pull that information from, and what does `ReadRef` return. For the sake of brevity, and the fact that it will be covered in the third part, I'll omit the details but go directly to the important part: the `Deserializer` class implements multiple functions that read from a `ReadStream` object and advance an internal position pointer that represents the current position into the stream, where which the next read function will read from. The initial position is the address snapshot's base address.

It's necessary to know where exactly this stream offset is by the moment `ReadRoots` is called, to find where into the snapshot you'll find the first serialized entry of the object store. For now, I'll define the offset to be:

`OFFSET_TO_OBJECT_STORE = sizeof(int32_t) + sizeof(int64_t) + sizeof(int64_t) + (SNAPSHOT_HASH_LEN) + (SNAPSHOT_FEATURES_LEN + 1) + sizeof(ULEB128) + sizeof(ULEB128) + sizeof(ULEB128) + sizeof(ULEB128) + sizeof(ULEB128) + CLUSTERS_LEN ;`

`OFFSET_TO_ROOT_LIBRARY_REF_ID = OFFSET_TO_OBJECT_STORE + K * sizeof(ULEB128)`;

where `K` is the number of fields declared *before* `root_library_` in the `ObjectStore` class definition. (All these values will make sense after the third part). By the `ULEB128` type is variable-size, so `sizeof(ULEB128)` is just a simplification.

You might be asking yourself what the `ULEB128` type is, and for those readers who do not know, let us quickly explain it. `LEB128` is an encoding that is meant to pack numbers in the least amount of bytes as possible. For example, let us call N the number of objects in a cluster could most of the times be codified as a canonical unsigned char or an unsigned short, but we cannot make the assumption that that will be the case for *every* N. Still, if we, unsure of the size, choose an unsigned long 64 bits in size so that we might cover all cases, it would be a total waste that most numbers will end up not using 6+ most significative bytes, as they will be null. To avoid this, we encode integers using `LEB128` (`ULEB128` for unsigned integers) by doing the following:

1. Take the canonical representation of the number in binary, and pad it with 0s until the bits are a multiple of 7.
2. Make groups of seven bits, set the MSb of all bytes but the last one to 1 to indicate that more bytes of information follow.
3. Set the last byte's MSb to 0 to indicate end-of-number (EON).

Now, we have to be careful, because if we observe Dart's implementation of ULEB128, it is not quite like I described, instead, the usage of `0` and `1` to mark the end and continuation of a stream is swapped. This is, it is the same as I just described, just that you set the MSb to `0` to indicate that more bytes follow and `1` to indicate EON. From now on, we will call `MULEB128` and `MLEB128` to the unsigned and signed modified LEB128 variants that Dart employs to serialize integer data to the snapshot.

What do we find once we compute this value, what exactly is at this offset? Well, the answer might initially be disappointing as it is NOT a pointer, but a *reference ID* (hereafter *RefID*). Again, this is another term involved in the serialization/deserialization that we'll be analyzing in greater detail in the third part, but basically during the serialization process, individual objects are each given a reference ID, in increments of one, as they are written to the image. At some point, the object that represents the root library is written, and some time later, when the object store contents are serialized, the serializer will take whatever object `root_library_` is pointing to, get its reference ID and serialize it in the corresponding entry, which is what we found. 

The next natural course of action is to try to find a way to our serialized `Library` object using this ID. One thing you should know is that the serialized root library `Library` object itself does not contain information about whether or not it is a root library, this is, it isn't aware of its special status, meaning that the only way to find it is to look through all of the serialized library objects and match the one whose RefID coincides with the one we found in the object store. Let's take a look at how `ReadRef` works:

`app_snapshot.cc`

```c++
ObjectPtr ReadRef() { return Ref(ReadRefId()); }
```

```c++
  ObjectPtr Ref(intptr_t index) const {
    ASSERT(index > 0);
    ASSERT(index <= num_objects_);
    return refs_->untag()->element(index);
  }
```

The `Ref` function returns an object at the position `index` on the `refs_` array, where `index = RefID`. I have not explained to you what the `refs_` array is yet, but one can do without knowing what it is for now, and instead realize that this behavior is not of use to us, not if what we are doing is static analysis of the snapshot. This is because `ReadRef` will return a *pointer* to the object in memory, and not an offset. This is natural, of course, as this `ReadRoots` call occurs **after** the clusters have been deserialized and in them are objects mapped to the heap, so the roots will be filled with the actual objects in memory.

In order to statically find the serialized `Library`, we need to find the library with RefId = `root_library.refid` in the serialized snapshot. And for that we will have to iterate and parse the snapshot data contained in the ELF symbol `kDartIsolateSnapshotData`. In order to do this, we need to understand what exactly is the format Dart uses to store heap information, what is stored there and how. Given that we cannot truly continue this section without that prerequisite knowledge, let us first address the main topic that brought you here in the first place, before going back to finding the entry point and root library. Thus let's move on to the serialization and deserialization mechanism as implemented by the Dart virtual machine.

## Part 3 - Serialization/deserialization mechanism

Dart supports multiple features such as garbage collection, runtime type checks, reflection and metaprogramming, etc... I'm no expert nor much less when it comes to the programming and implementation of virtual machine or compilers and what should and should not be in the final ready-to-run binary file that is the result of a compilation process, but I assume with quite a bit of certainty that these features are enabled by the generation and later runtime usage of compilation metadata, such as argument descriptors, type descriptors, function stack descriptors, etc... All of which backs the features I just mentioned. 

Many languages and runtime environment have a custom mechanism to store metadata for posterior usage during process execution. In Dart's case, all of that information is stored as a serialized *snapshot*. This snapshot is created using compile-time objects and immediate values and contains all kind of information. During the initialization of a Flutter application, this snapshot is read from the `libapp.so` ELF file, and then parsed and augmented into the process' memory. Most of it being written on the heap. It should suffice with covering the whole reading (deserialization) mechanism, as it is symmetrical to the writing (serialization) process, so that is what you'll mostly see here in this third chapter, but if I find something is easier understood with either of them, I'll reserve myself the freedom to choose that one in particular to explain a point. With this, the basis of the project will be laid out. I'll divide this chapter in two: the serialization process for data and the serialization process for code.

### Data serialization/deserialization

During compilation, the compiling/assembling flow creates multiple object instances of internal types which are later used by the Dart code and Dart runtime during process execution. These objects inherit from the `Object` class, the base class for all of them. It would be better if I gave a concise examples of the kind of objects created during this process, to get a better idea of what information is saved in a snapshot. For example, if the flow graph reader sees a function definition block, a `Function` instance will be created, representing said function, containing pointers to it's code, stack map, parameter descriptor, signature descriptor, etc...

The object types do NOT contain any specific information at all, though, in fact, in memory, all `Object` instances look the exact same. This is because classes inheriting from `Object`, such as `Function` do not declare any particular member fields, but rather, they all have a single data member inherited from `Object`, this being `ptr_`. This `ptr_` field is an object of type `klass##Ptr`, and it is also a thin wrapper around a `uword` pointer type, `tagged_pointer_` (or `compressed_pointer_`, if enabled). These two classes are abstraction layers on top of the real data, in charge of implementing behavior and heap operations, respectively. It is actually this `tagged_pointer_` the pointer type that points to the actual object in the heap that possesses actual fields an information. The `tagged_pointer_` will be casted to `Untagged##klass*` whenever it is necessary to access the actual object behind it. Finally, the `Untagged##klass` object behind the pointer is the one containing the data fields representing a certain type. For example, the `UntaggedFunction` class has the `signature`, `entry_point`, `name`, etc... fields. These fields are the ones that get serialized onto the snapshot when the respective cluster for an object type is serialized. But how does this serialization occur then? It is divided in three steps:

1. Tracing all objects by walking the object graph by calling the `trace` step.
2. Assigning a `refid` and additional stuff by calling the `alloc` step.
3. Writing the `refid` of all (pointer/non-fundamental) fields of the object by calling the `fill` step.

Both the `alloc` and `fill` steps write to the *clustered stream*, this is just buffer holding the information before its ultimately written to the snapshot in the final binary. So far, I've been mentioning the term *cluster* without first defining what it is in this context. It's actually simple: a cluster is a grouping of objects sharing the same `cid`, mutability and canonicality (with a few exceptions not worth mentioning). This is, all objects belonging to the same class are grouped and serialized together. This is the job of the multiple `SerializationCluster` classes, for example, strings are serialized by the `StringSerializationCluster`. Without further ado, let us discuss each step one by one, starting with the simplest one, the `Trace` step.

### Trace step

During compilation multiple types of objects are created as we just saw. And each of the clusters need to write the number of objects, their fields, etc... To the clustered stream. For this to happen, the serialization logic must first be aware of the objects it is going to serialize. Each serialization cluster holds a field `objects_` which is an array of ALL (reachable) objects of a certain type. During object creation, there is no control structure in charge of organizing objects in such manner, meaning objects lay unordered on the heap and objects of the same type are not necessarily next to each other.

The classification of objects and therefore grouping them under a cluster is the job of the `Trace` step. The `Trace` step will first create an empty stack structure, and push the program `roots` to it (the `roots` are objects from which all other objects can be presumably reached), it then pops the top object from the stack, inspects it, checks its fields, and if they are not fundamental types (such as a `Smi`) then they too get pushed into the stack, and the process repeats until the stack is empty. This recursive operation is the object graph traversal. Eventually, every object (except for base objects) should be identified and added to the `objects_` array in their corresponding cluster. I do not know in which or even if there are circumstances where  an object might be unreachable starting at one of the roots of the graph, nor is that relevant for our discussion. Notice: the `Trace` process does not write anything to the clustered stream. It merely prepares all supplies that the following two steps need. Here's an example of what `Trace` does for the `TypeParametersSerializationCluster` cluster:

```c++
  void Trace(Serializer* s, ObjectPtr object) {
    TypeParametersPtr type_params = TypeParameters::RawCast(object);
    objects_.Add(type_params);
    PushFromTo(type_params);
  }
```

The `PushFromTo` function does the recursion: each raw type declares two methods: `from` and `to_snapshot`, those are used to compute the starting and final offsets of the type's field. So `PushFromTo` uses those two methods to iterate through the class's fields, and push a pointer to them to the stack, and the process continues.

### Alloc step

Next comes the `Alloc` step. After a cluster has its complete collection of `objects_` these must be serialized. All of the clusters are iterated, and their `WriteAlloc` method is called. This method does very little, as it is not in charge of serializing the properties (except in a few cases, such as fundamental types). For the majority of clusters, this function will just write the number of objects in the cluster (as a modified ULEB128) and then iterate through the `objects_` array, assigning a `refid` to each of them. I have mentioned the `refid` (short for reference identification) a few times before. This number is used to uniquely identify each object during serialization, and in fact, whenever an object is referenced by another object, i.e, a field points to another object, the pointed object's `refid` is what gets serialized onto the snapshot. 

The one other general job of the `Alloc` step is to serialize the length of variable-sized objects so the memory they will use is pre-allocated during their respective `ReadAlloc`. We can see this in `ArraySerializationCluster`, for example. Finally, there are two small exceptions to the tasks I just mentioned, these are `Mint` and `Smi`. The `WriteFill` for the serialization class in charge of those two types is empty, so it is a no-op. As a result, it is actually the `alloc` step in charge of the whole serialization process for these two types. So in addition to writing the number of objects, it also writes their values. Here's a few examples of the `WriteAlloc` function, for a few of the serializer classes:

`app_snapshot.cc/MintSerializationCluster`

```c++
  void WriteAlloc(Serializer* s) {
    s->WriteUnsigned(smis_.length() + mints_.length()); // 1
    for (intptr_t i = 0; i < smis_.length(); i++) {
      SmiPtr smi = smis_[i];
      s->AssignRef(smi); // 2
      AutoTraceObject(smi);
      const int64_t value = Smi::Value(smi);
      s->Write<int64_t>(value); // 3
      if (!Smi::IsValid(value)) {
        // This Smi will become a Mint when loaded.
        target_memory_size_ += compiler::target::Mint::InstanceSize();
      }
    }
    for (intptr_t i = 0; i < mints_.length(); i++) {
      MintPtr mint = mints_[i];
      s->AssignRef(mint); // 2
      AutoTraceObject(mint);
      s->Write<int64_t>(mint->untag()->value_); // 3
      // All Mints on the host should be Mints on the target.
      ASSERT(!Smi::IsValid(mint->untag()->value_));
      target_memory_size_ += compiler::target::Mint::InstanceSize();
    }
  }
```

1. The total count of `Smi` and `Mint` objects is serialized.
2. Both `Smi` and `Mint` objects are assigned their respective `refid`.
3. Their values (`Smi` and `Mint` are used to represent compile-time integer values) are written down.

`app_snapshot.cc/StringSerializationCluster`

```c++
  void WriteAlloc(Serializer* s) {
    const intptr_t count = objects_.length();
    s->WriteUnsigned(count); // 1
    ReorderObjects(s);
    for (intptr_t i = 0; i < count; i++) {
      StringPtr str = objects_[i];
      s->AssignRef(str); // 2
      AutoTraceObject(str);
      const intptr_t cid = str->GetClassIdOfHeapObject();
      const intptr_t length = Smi::Value(str->untag()->length());
      const intptr_t encoded = EncodeLengthAndCid(length, cid);
      s->WriteUnsigned(encoded); // 3
      target_memory_size_ +=
          cid == kOneByteStringCid
              ? compiler::target::OneByteString::InstanceSize(length)
              : compiler::target::TwoByteString::InstanceSize(length);
    }
    WriteCanonicalSetLayout(s);
  }
```

Again we see something very similar. The number of objects is written, each object is then assigned a unique `refid` and finally and unlike the previous example, an additional value, `encoded` which encodes the string's length as a `Smi` with a one bit shift to the left. The free bit resulting from the shift is used to encode the type, `1` if it's a two byte string, `0` otherwise. As seen from the serialization point of view, this step being called `Alloc` does not make much sense. But its deserialization counterpart, this is, the process that reads what was written by `WriteAlloc` will *allocate* the necessary memory for every object beforehand, in anticipation for their internal references and data to be *filled* later, during the next step.

### Fill step

Lastly, there's the `Fill` step. As you might have already guessed, this is where the fields for all objects are serialized. Now, and again, not every value is serialized in the same way. For fundamental values (such as numbers), their plain value is written, often as `MULEB128`, but normal integers can be written too (such as the ones written with `WriteFixed`). For compound object fields, a `refid` is written instead. Similarly to `Trace`, a method analogous to `PushFromTo` is used for multiple types, only, instead of pushing objects pointed to by each of the pointer fields into the `Trace` stack in order to continue the object graph traversal, their `refid`s are written to the clustered stream. 

Here's a fact: the order in which object's are serialized during the `Fill` step is the same order as in the `Alloc` step. This means that during deserialization, after we completed the `Alloc` step we will have a complete set of objects whose references haven't been resolved yet. In that case, we can set the `refid` counter back to 1, and start deserializing the `Fill` stream, if we stored the pointers to the objects we pre-allocated during `Alloc` in simple dynamic array, we would now  be able to use this counter to index the array, and in fact, this is **exactly** what the `refid` is for, and what Dart does with it: during `Alloc`, objects are pre-allocated with the information read from the `Alloc` stream, each assigned a `refid` and consequently appended to the `refs_` array, an array of object pointers. This array becomes complete after `Alloc`, with every object that exists in the snapshot stored in it. Then, during `Fill`, the array is indexed by `refid` to resolve the internal references. More precisely, each cluster holds two integers representing the the range of assigned `refid`.

As an example, let us see the analogous function to `WriteFill` that is executed during deserialization: `ReadFill`. Consider what happens for this object `N` with made-up reference ID values during `ReadFill`:

```c++
object N -> ref_id = 50
{
	int size;
	object A; -> ref_id = 56
	object B; -> ref_id 67
}
```

When it's `N`'s turn to be read from the clustered stream, the `Fill` step will:

1. Read `size = stream.ReadUnsigned()` and set `refs_[counter = 50].size = size`.
2. Read `ref_id = stream.ReadRef()` and set `refs_[counter = 50].A = refs_[ref_id = 56]`.
3. Read another `ref_id = stream.ReadRef()` and set `refs_[counter = 50].B = refs_[ref_id = 67]`.

Remember, the `counter` is simply the number of a local counter variable that changes in increments of one for every object that gets deserialized. In this case, `N` was the `50 - num_base_objects`th object written down to the stream (in both `WriteAlloc` and `WriteFill`) and thus, it is also the `50 - num_base_objects`th object to be read from the stream (in both `ReadAlloc` and `ReadFill`.

The end of the `Fill` steps results in an array of pointers to heap-allocated memory, where the object's actual data lives, `refs_`.  In summary, this will complete the reconstruction of the original object graph, and all relationships between its objects. For the purpose of providing more clarity or rather fidelity in the reconstruction of source code during decompilation, you would have realized that this process is of vital importance: at the end of it, we will, for example, have a `Class` object whose `name` field of type `StringPtr` points to a `UntaggedString` object containing the class's literal name. For non-obfuscated builds (which is Flutter's default) this allows for a more clear final image of what the original sources might have look like. Finally here's a real example of `ReadFill`:

`app_snapshot.cc/ArrayDeserializationCluster`

```c++
  void ReadFill(Deserializer* d_) override {
    Deserializer::Local d(d_);

    const intptr_t cid = cid_;
    const bool stamp_canonical = is_root_unit_ && is_canonical();
    for (intptr_t id = start_index_, n = stop_index_; id < n; id++) { // 1
      ArrayPtr array = static_cast<ArrayPtr>(d.Ref(id));// 2
      const intptr_t length = d.ReadUnsigned(); // 3
      Deserializer::InitializeHeader(array, cid, Array::InstanceSize(length),
                                     stamp_canonical, is_deeply_immutable()); // 4
      if (Array::UseCardMarkingForAllocation(length)) [[unlikely]] {
        array->untag()->SetCardRememberedBitUnsynchronized();
        Page::Of(array)->AllocateCardTable();
      }
      array->untag()->type_arguments_ =
          static_cast<TypeArgumentsPtr>(d.ReadRef()); // 5
      array->untag()->length_ = Smi::New(length); 
      for (intptr_t j = 0; j < length; j++) { // 6
        array->untag()->data()[j] = d.ReadRef(); // 6
      }
    }
  }
```

1. For every `klass##DeserializationCluster` class, the `start_index_` and `stop_index_` unsigned values are determined during `ReadAlloc`. These are the `refid`s of the first and last objects of type `klass`.
2.  The `refs_` array is indexed to recover the pointer to the current `Array` object we are currently filling.
3.  The length is read from the clustered stream.
4. Every object has a `tags_` field containing metadata for it, it is initialized here.
5. The type of the objects inside the array is obtained, this type is described by a `TypeArguments` object.
6. Finally, the clustered stream is iterated and the `refid` of each of the objects inside the array is recovered, `ReadRef` will return the object pointer corresponding to whatever `refid` it read. And finally, it is assigned to the `jth` index of the array.

Definitions for `d.Ref` and `d.ReadRef`:

`app_snapshot.cc`

```c++
    ObjectPtr Ref(intptr_t index) const {
      ASSERT(index > 0);
      ASSERT(index <= d_->num_objects_);
      return refs_->untag()->element(index);
    }
```

```c++
    ObjectPtr ReadRef() { return Ref(ReadRefId()); }
```

(`ReadRefId` is the actual function that reads the `refid` and advances the stream pointer).

### Roots serialization/deserialization and writing .rodata to the ELF

After the clusters are fully serialized to the onto the clustered stream, a few more things occur before we can finally say the isolate's data snapshot is complete. First, the program roots are too, and lastly the read only objects are written with the rest of the clustered stream to the ELF image. Ultimately, the data snapshot layout is `header` :: `clusters` :: `roots` :: `rodata objects`. I've mentioned the program roots before, more specifically, in part two I mentioned how the *object store* contained a reference to the isolate's root library, and the fact that the root library was the `Library` object holding a reference to the isolate's entry-point, which is by default `main`. 

In fact, the program roots and the object store are pretty much synonymous, although it would be more technically precise to say that the object store is contained in the program roots. But for now, it suffices to know that the object store is one of the last pieces of information to be deserialized, and we can safely ignore the rest of components that make up the program roots. Now, I introduced the concept of the object store earlier in part 2, so let expand upon it here. This structure really is just an array of multiple `refid` each pointing to a particular and unique object, one that's special for the runtime, and will probably be reused multiple times throughout the process execution. These objects are shared by all isolates in a group. As an example, here's a few entries:

`object_store.h`

```c++
  // [...]                                                                     
  RW(Class, bool_class)                                                        \
  RW(Class, array_class)                                                       \
  RW(Type, array_type)                                                         \
  RW(Class, immutable_array_class)                                             \
  RW(Class, growable_object_array_class)                                       \   
  // [...]
  RW(Library, math_library)                                                    \
  RW(Library, mirrors_library)                                                 \
  RW(Library, native_wrappers_library)                                         \
  RW(Library, root_library) // <------
  // [...]
```

As you can see, and just as we saw on part 2, one of the entries is `root_library`, which we wanted to recover from the serialized data. These entries are all serialized as a contiguous array of `refid`, the order you see the declarations in code is the exact same order in which they get serialized and conversely deserialized from the snapshot. Thus, one aspect to consider for a custom snapshot reader is the commit (more ideally, tag) with which the SDK that Flutter framework uses was compiled, as this order is not guaranteed between releases, and a single switch or addition will obviously break the parsing. There are many other interesting entries, and a great part of them are code stubs for common operations, such as the allocation of a `float32x4` or the implementation of the `await` keyboard, among others. Please feel free to take a look at the code to better understand what the object store is in more detail, if you so desire.

I mentioned the order in which the object store is serialized, let's analyze it from source:

`app_snapshot.cc`

```c++
  for (SerializationCluster* cluster : clusters) {
    cluster->WriteAndMeasureFill(this);
  }

  roots->WriteRoots(this);
```

We can see this occurs right after the `Fill` process (thus right after the fill area). The `WriteRoots` function writes the object store, the `initial fields`, the `initial shared fields` and the `dispatch table` (for precompiled snapshots only), in that order. For now, we only care about the object store.

Right after the roots are written, the `Serializer::Serialize` function from where all of the `Trace`, `WriteAlloc`, `WriteFill` and `WriteRoots` functions were called, returns. It is now that we have all the pieces we need in order to generate the full ELF file containing the snapshot exported as the `kDartIsolateSnapshotData` symbol. The creation of the disk image that is to ultimately become `libapp.so` is the job of the `ImageWriter` class.

`image_snapshot.cc`

```c++
void ImageWriter::Write(NonStreamingWriteStream* clustered_stream, bool vm) {
  // [...]

  WriteBss(vm);

  offset_space_ = vm ? IdSpace::kVmText : IdSpace::kIsolateText;
  WriteText(vm);

  offset_space_ = vm ? IdSpace::kVmData : IdSpace::kIsolateData;
  WriteROData(clustered_stream, vm);
} 
```

Here we see the three functions in charge of generating the final ELF image on disk. And the one we care about in this section is `WriteROData`. All this function does is append the read-only objects to the end of the clusters and then write out all of the clustered stream to the assembly stream, which is the actual file stream corresponding to the ELF being generated.

### Code serialization/deserialization

Now, the compilation process does not only generate metadata in the form of objects that describe a logical structure and enable reflection of the compiled program. It also, of course, generates code. This code we will analyze is an AOT pre-compiled target-specific machine code that's serialized as well, only, it is serialized under the instruction snapshot, instead of the data snapshot, and multiple objects in the data snapshot (such as functions and closures) have pointers into it (e.g, a `Function` pointing to its entry point). Code serialization though is way more straightforward. 

Code serialization happens right after the data is serialized onto the clustered stream, inside the `WriteText` function in `ImageWriter`. Padding, trampoline and raw code blocks are written accordingly depending on the `instructions_` array that was built before during the `PrepareInstructions` function, in the `Serializer::Serialize` method. But wait, if instructions are serialized AFTER data, how does a `Code` object know where its instructions will live? When a `Code` object is serialized, one of the fields that is written is the offset into the text section where its associated raw instructions will live (pre-calculated, as at this point the instructions have NOT been written yet), this offset is obtained through the `GetTextOffsetFor` helper, and it is the mechanism that enables a code object will be created and made to point to the correct instructions during deserialization.

\[More on this later, as this is more important when it comes to the disassembly and decompilation.]

## Extra: common code flows through the object-pool and the dispatch table

Dart supports and emits three different instruction patterns when it encounters a method call during compilation. Depending on the context surrounding this method call, a decision will be made out of the three. These possible instructions are:

* Static call: the method's code is referenced directly, no jump through the dispatch table or switchable call path is taken. This call specialization is available when the compiler can determine with certainty what is gonna be the receivers real type during compilation time.

* Dispatch table call: the method's identity is resolved at runtime using the receivers class ID and the method's name, but out of a known list of possible methods, given the interface/abstract class for the receiver is known at compile time and runtime.

* Instance call: also called "switchable call", both the interface type and the actual type are unknown at compile time. This will cause the emission of a switchable call stub that will try and determine, also using the receiver's class ID and the method name, the corresponding implementation, at runtime, and cache its result in the object pool.

Say we have the following code snippet:

```dart
Shape shape = new Circle();
shape.draw();
```

Indeed, this is one very common OOP pattern: upcasting. The general solution for this kind of scenario leads to the implementation of a **virtual table** associated with the runtime type (`Circle` in this case), and the emission of an indirect call through said table. But notice how this would be a non-optimal solution. It is guaranteed that when in the `shape.draw();` call-site, `shape` will always be of type `Circle`. So no virtualization is necessary, it is trivial to know the type at compile time. In this case, Dart performs *devirtualization* on the code, emitting a faster, direct, static call, instead of what would've normally been a dispatch table call. On the documentation itself we read:

"If the compiler can not devirtualize a call site, then it chooses a dispatch mechanism based on whether the receiver's static type is `dynamic` or not. Calls on `dynamic` receiver use switchable calls. All other calls go through a _global dispatch table_."

This statement summarizes very well how one of the three call types above are emitted. Let us see now the code patterns resulting from each resolution type, so that we recognize these instruction sequences and know that we are dealing with such an scenario.

### InstanceCallInstr

This is the most generic case of the three, and as such, it is an optimization candidate for the call specializer (there's a whole source file dedicated to call specialization that I'll be bringing up sometimes). When the compile-time type of the receiver is `dynamic`, instruction is emitted. For ARM64, we can see the following:

`flow_graph_compiler_arm64.cc`

```c++
void FlowGraphCompiler::EmitInstanceCallAOT(const ICData& ic_data,
                                            intptr_t deopt_id,
                                            const InstructionSource& source,
                                            LocationSummary* locs,
                                            Code::EntryKind entry_kind,
                                            bool receiver_can_be_smi) {

  // [...]
  const Code& initial_stub = StubCode::SwitchableCallMiss();
  // [...]

  __ LoadImmediate(R4, 0);
  __ LoadFromOffset(R0, SP, (ic_data.SizeWithoutTypeArgs() - 1) * kWordSize);
  
  // [...]

  CLOBBERS_LR(__ LoadDoubleWordFromPoolIndex(LR, R5, stub_index)); // object pool access
  CLOBBERS_LR(__ blr(LR));
}
```

We can see 4 high-level Dart assembler instructions here:

* `LoadImmediate`
* `LoadFromOffset`
* `LoadDoubleWordFromPoolIndex`
* `blr`

Here, the `__` prefix before an assembler call is a macro defined as follows:

```c++
#define __ assembler()->
```

The third instruction, `LoadDoubleWordFromPoolIndex`, is a "higher-level" Dart assembler instruction, in the sense that the outputted assembly code can be more than one instruction. On the other hand, the other three are simple enough, for example, `__ blr`  literally emits a simple `blr` ARM64 instruction, and `__ LoadImmediate` emits a standalone `movz`. The resulting assembly thus looks like this:

```asm
movz R4, #0
ldr R0, [R15, #receiver_offset] ; receiver_offset = (ic_data.SizeWithoutTypeArgs() - 1) * kWordSize
ldp  R30, R5, [R27, #pool_offset]
blr R30
```

In turn, when compiled, this looks like the following binary output:

```
04 00 00 D2
E0 RR RR RR 01 01 RR RR RR F9
7E P0 01 01 11 01 PP PP PP A9
C0 03 3F D6
```

Where R and P are placeholders for the actual value of the constants, and should be treated as wildcards by the decompiler. After the receiver and method are resolved by the runtime call to `SwitchableCallMiss`, the object pool stub entry is patched and replaced by the actual method address, in an analogous manner to how GOT patching works in a dynamically linked ELF executable.

### DispatchTableCallInstr

When the compiler can determine the interface or abstract type during compilation time, but it cannot further know the exact runtime type, it resorts to a dispatch-table call instruction emission. Take for example a function such as this:

```dart
function call_draw(Shape shape)
{
	// [...]
	shape.draw();
}
```

This function can have multiple call-sites, each potentially being capable of passing one or more subtypes as the real runtime type. In an scenario like this, it is impossible to devirtualize a call, thus an indirect jump through the dispatch table is needed. The compiler will emit instructions that record an identifier (the name of the function) and use it to determine, during runtime, the dispatch-table index using the runtime type's identifier as well, as a composite selector. Let us see the instruction patterns:

`flow_graph_compiler_arm64.cc`

```c++
void FlowGraphCompiler::EmitDispatchTableCall(
    int32_t selector_offset,
    const Array& arguments_descriptor) {
  const auto cid_reg = DispatchTableNullErrorABI::kClassIdReg;
  // [...]
  if (!arguments_descriptor.IsNull()) {
    __ LoadObject(ARGS_DESC_REG, arguments_descriptor);
  }
  const intptr_t offset = selector_offset - DispatchTable::kOriginElement;
  CLOBBERS_LR({
    ASSERT(cid_reg != LR);
    __ AddImmediate(LR, cid_reg, offset);
    __ Call(compiler::Address(DISPATCH_TABLE_REG, LR, UXTX,
                              compiler::Address::Scaled));
  });
}
```

Here, the possible instructions vary given a conditional is being used. Let us take a look at `LoadObject` first and see what it can emit:

```c++
void Assembler::LoadWordFromPoolIndex(Register dst,
                                      intptr_t index,
                                      Register pp) {
  ASSERT((pp != PP) || constant_pool_allowed());
  ASSERT(dst != pp);
  Operand op;

  const uint32_t offset = target::ObjectPool::element_offset(index);
  const uint32_t upper20 = offset & 0xfffff000;
  if (Address::CanHoldOffset(offset)) {
    ldr(dst, Address(pp, offset));
  } else if (Operand::CanHold(upper20, kXRegSizeInBits, &op) ==
             Operand::Immediate) {
    const uint32_t lower12 = offset & 0x00000fff;
    ASSERT(Address::CanHoldOffset(lower12));
    add(dst, pp, op);
    ldr(dst, Address(dst, lower12));
  } else {
    const uint16_t offset_low = Utils::Low16Bits(offset);
    const uint16_t offset_high = Utils::High16Bits(offset);
    movz(dst, Immediate(offset_low), 0);
    movk(dst, Immediate(offset_high), 1);
    ldr(dst, Address(pp, dst));
  }
}
```

We can see that depending on the size of the offset, different instructions are emitted, with:

```c++
movz(dst, Immediate(offset_low), 0);
movk(dst, Immediate(offset_high), 1);
ldr(dst, Address(pp, dst));
```

Resulting in the longest machine-code sequence. The other two instructions look like this:

```c++
void Assembler::AddImmediate(Register dest,
                             Register rn,
                             int64_t imm,
                             OperandSize sz) {
  ASSERT(sz == kEightBytes || sz == kFourBytes);
  int width = sz == kEightBytes ? kXRegSizeInBits : kWRegSizeInBits;
  Operand op;
  if (imm == 0) {
    if (dest != rn) {
      mov(dest, rn);
    }
    return;
  }
  if (Operand::CanHold(imm, width, &op) == Operand::Immediate) {
    add(dest, rn, op, sz);
  } else if (Operand::CanHold(-static_cast<uint64_t>(imm), width, &op) ==
             Operand::Immediate) {
    sub(dest, rn, op, sz);
  } else {
    ASSERT(rn != TMP2);
    LoadImmediate(TMP2, imm);
    if ((dest == CSP) || (rn == CSP)) {
      add(dest, rn, Operand(TMP2, UXTX, 0), sz);
    } else {
      add(dest, rn, Operand(TMP2), sz);
    }
  }
}
```

With 5 possible different emissions, also depending on the immediate operand size. Finally the `Call` helper, being the simplest one out of the three:

```c++
  void Call(Address target) {
    CLOBBERS_LR({
      ldr(LR, target);
      blr(LR);
    });
```
### StaticCallInstr

If a compiler pass manages to de-virtualize a method call, it will become a direct call, and essentially the behavior for this call is identical to that of a globally-scoped function call. At the same time, this instruction does not need any indirection at all and unsurprisingly is thus the simplest out of the three. Rescuing the example above, a static call devirtualization candidate can look like this:

```dart
Shape shape = new Circle();
shape.draw();
```

And the code emitted is the following:

```c++
void Assembler::GenerateUnRelocatedPcRelativeCall(intptr_t offset_into_target) {
  // Emit "bl <offset>".
  EmitUnconditionalBranchOp(BL, 0);

  PcRelativeCallPattern pattern(buffer_.contents() + buffer_.Size() -
                                PcRelativeCallPattern::kLengthInBytes);
  pattern.set_distance(offset_into_target);
}
```

A single `bl <offset>` instruction is emitted. So identifying these is trivial: compute the absolute address from the offset, and find out whether it lies within a `Function` using a reverse PC lookup aided by the instruction table. There's another case, where `CanPcRelativeCall` returns false (indicating that it is NOT possible to use pc-relative calls), but it is equally simple. Instead of a relative offset to the instruction, the absolute address itself is used, simplifying the job.