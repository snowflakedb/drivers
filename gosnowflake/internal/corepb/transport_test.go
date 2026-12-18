package corepb

import (
	"context"
	"errors"
	"testing"

	"google.golang.org/protobuf/proto"
)

type transportFunc func(ctx context.Context, service, method string, request []byte) (int, []byte, error)

func (f transportFunc) HandleMessage(ctx context.Context, service, method string, request []byte) (int, []byte, error) {
	return f(ctx, service, method, request)
}

func respondWith(t *testing.T, code int, message proto.Message) transportFunc {
	t.Helper()
	body, err := proto.Marshal(message)
	if err != nil {
		t.Fatal(err)
	}
	return func(context.Context, string, string, []byte) (int, []byte, error) {
		return code, body, nil
	}
}

func TestClientSendsServiceAndSnakeCaseMethodAndDecodesResponse(t *testing.T) {
	var gotService, gotMethod string
	reply := respondWith(t, CodeSuccess, &DatabaseNewResponse{DbHandle: &DatabaseHandle{Id: 7, Magic: 11}})
	client := NewDatabaseDriverClient(transportFunc(func(ctx context.Context, service, method string, request []byte) (int, []byte, error) {
		gotService, gotMethod = service, method
		return reply(ctx, service, method, request)
	}))

	response, err := client.DatabaseNew(context.Background(), &DatabaseNewRequest{})

	if err != nil {
		t.Fatalf("DatabaseNew() error = %v", err)
	}
	if gotService != "DatabaseDriver" || gotMethod != "database_new" {
		t.Fatalf("sent %s.%s, want DatabaseDriver.database_new", gotService, gotMethod)
	}
	if got := response.GetDbHandle(); got.GetId() != 7 || got.GetMagic() != 11 {
		t.Fatalf("DatabaseNew() handle = %v, want id 7 magic 11", got)
	}
}

func TestClientReturnsServiceErrorForApplicationError(t *testing.T) {
	client := NewDatabaseDriverClient(respondWith(t, CodeApplicationError, &DriverException{Message: "boom"}))

	_, err := client.DatabaseNew(context.Background(), &DatabaseNewRequest{})

	var serviceErr *ServiceError[*DriverException]
	if !errors.As(err, &serviceErr) {
		t.Fatalf("DatabaseNew() error = %v (%T), want *ServiceError[*DriverException]", err, err)
	}
	if got := serviceErr.Detail.GetMessage(); got != "boom" {
		t.Fatalf("Detail.Message = %q, want %q", got, "boom")
	}
	if got, want := err.Error(), "DatabaseDriver.database_new failed: boom"; got != want {
		t.Fatalf("Error() = %q, want %q", got, want)
	}
}

func TestClientReturnsTransportErrorForAnyOtherCode(t *testing.T) {
	for _, code := range []int{CodeTransportError, 7} {
		client := NewDatabaseDriverClient(transportFunc(func(context.Context, string, string, []byte) (int, []byte, error) {
			return code, []byte("unknown method"), nil
		}))

		_, err := client.DatabaseNew(context.Background(), &DatabaseNewRequest{})

		var transportErr *TransportError
		if !errors.As(err, &transportErr) || transportErr.Message != "unknown method" {
			t.Fatalf("code %d: DatabaseNew() error = %v (%T), want a TransportError with the core's message", code, err, err)
		}
	}
}

func TestClientWrapsTransportFailureWithServiceAndMethod(t *testing.T) {
	failure := errors.New("library not loaded")
	client := NewDatabaseDriverClient(transportFunc(func(context.Context, string, string, []byte) (int, []byte, error) {
		return 0, nil, failure
	}))

	_, err := client.DatabaseNew(context.Background(), &DatabaseNewRequest{})

	if !errors.Is(err, failure) {
		t.Fatalf("DatabaseNew() error = %v, want it to wrap %v", err, failure)
	}
	if got, want := err.Error(), "DatabaseDriver.database_new: library not loaded"; got != want {
		t.Fatalf("Error() = %q, want %q", got, want)
	}
}

func TestLimitedCancellationMethodDoesNotDispatchWithCancelledContext(t *testing.T) {
	client := NewDatabaseDriverClient(transportFunc(func(context.Context, string, string, []byte) (int, []byte, error) {
		t.Fatal("the call was dispatched")
		return 0, nil, nil
	}))
	ctx, cancel := context.WithCancel(context.Background())
	cancel()

	_, err := client.ArrowStreamGetNextBatch(ctx, &ArrowStreamGetNextBatchRequest{})

	if !errors.Is(err, context.Canceled) {
		t.Fatalf("ArrowStreamGetNextBatch() error = %v, want context.Canceled", err)
	}
}

func TestLimitedCancellationMethodDispatchesWithoutCancellation(t *testing.T) {
	reply := respondWith(t, CodeSuccess, &ArrowStreamGetNextBatchResponse{})
	client := NewDatabaseDriverClient(transportFunc(func(ctx context.Context, service, method string, request []byte) (int, []byte, error) {
		if ctx.Done() != nil {
			t.Error("the transport received a cancellable context")
		}
		return reply(ctx, service, method, request)
	}))
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()

	if _, err := client.ArrowStreamGetNextBatch(ctx, &ArrowStreamGetNextBatchRequest{}); err != nil {
		t.Fatalf("ArrowStreamGetNextBatch() error = %v", err)
	}
}
